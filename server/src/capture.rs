//윈도우 한 프레임을 캡쳐해 가져오는 함수
use crate::display::{Display, find_display, wide_name};
use windows::Win32::Foundation::{E_POINTER, HMODULE, POINT};
use windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_UNKNOWN;
use windows::Win32::Graphics::Direct3D11::{
    D3D11_CREATE_DEVICE_FLAG, D3D11_SDK_VERSION, D3D11_TEXTURE2D_DESC, D3D11_USAGE_DEFAULT,
    D3D11CreateDevice, ID3D11Texture2D,
};
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory1, DXGI_ERROR_ACCESS_LOST, DXGI_ERROR_DEVICE_REMOVED, DXGI_ERROR_DEVICE_RESET,
    DXGI_ERROR_NOT_FOUND, DXGI_ERROR_UNSUPPORTED, DXGI_OUTDUPL_FRAME_INFO, DXGI_OUTPUT_DESC,
    IDXGIAdapter1, IDXGIFactory1, IDXGIOutput1,
};
use windows::Win32::Graphics::Gdi::{MONITOR_DEFAULTTOPRIMARY, MonitorFromPoint};
use windows::core::{Error, Interface, Result};

pub struct CapturedFrame {
    pub gpu_name: String,
    pub monitor_width: u32,
    pub monitor_height: u32,
    pub texture: ID3D11Texture2D,
    pub texture_desc: D3D11_TEXTURE2D_DESC,
    pub source_name: String,
}

pub fn capture_default_frame() -> Result<(CapturedFrame, Option<Display>)> {
    const VIRTUAL_DISPLAY_NAME: &str = "Vifrost";

    match capture_frame(None) {
        Ok(frame) => {
            // Windows can promote the virtual display to primary before capture starts.
            let display = find_display(VIRTUAL_DISPLAY_NAME)
                .ok()
                .filter(|display| display.source_name.eq_ignore_ascii_case(&frame.source_name));
            Ok((frame, display))
        }
        Err(primary_error) => {
            if !matches!(
                primary_error.code(),
                DXGI_ERROR_NOT_FOUND
                    | DXGI_ERROR_ACCESS_LOST
                    | DXGI_ERROR_DEVICE_REMOVED
                    | DXGI_ERROR_DEVICE_RESET
                    | DXGI_ERROR_UNSUPPORTED
            ) {
                return Err(primary_error);
            }

            let fallback = find_display(VIRTUAL_DISPLAY_NAME).and_then(|display| {
                let frame = capture_frame(Some(&display.source_name))?;
                Ok((frame, Some(display)))
            });
            fallback.map_err(|error| {
                Error::new(
                    error.code(),
                    format!(
                        "Primary capture failed ({primary_error}); {VIRTUAL_DISPLAY_NAME} fallback failed: {}",
                        error.message()
                    ),
                )
            })
        }
    }
}

/// Captures one frame from the requested display source, or the primary monitor by default.
pub fn capture_frame(source_name: Option<&str>) -> Result<CapturedFrame> {
    let (adapter, output, output_desc) = find_output(source_name)?;

    // The device must use the adapter that owns the selected output.
    unsafe {
        let adapter_desc = adapter.GetDesc1()?;
        let gpu_name = wide_name(&adapter_desc.Description);

        let mut device = None;
        let mut context = None;
        D3D11CreateDevice(
            &adapter,
            D3D_DRIVER_TYPE_UNKNOWN,
            HMODULE::default(),
            D3D11_CREATE_DEVICE_FLAG::default(),
            None,
            D3D11_SDK_VERSION,
            Some(&mut device),
            None,
            Some(&mut context),
        )?;
        let device = device.ok_or_else(|| Error::new(E_POINTER, "D3D11 device is missing"))?;
        let context = context.ok_or_else(|| Error::new(E_POINTER, "D3D11 context is missing"))?;
        let duplication = output.DuplicateOutput(&device).map_err(|error| {
            Error::new(
                error.code(),
                format!("DuplicateOutput failed: {}", error.message()),
            )
        })?;

        let mut frame_info = DXGI_OUTDUPL_FRAME_INFO::default();
        let mut resource = None;
        duplication
            .AcquireNextFrame(3000, &mut frame_info, &mut resource)
            .map_err(|error| {
                Error::new(
                    error.code(),
                    format!("AcquireNextFrame failed: {}", error.message()),
                )
            })?;

        // Keep ReleaseFrame on the error path as well as the success path.
        let frame = (|| -> Result<CapturedFrame> {
            let desktop_texture: ID3D11Texture2D = resource
                .ok_or_else(|| Error::new(E_POINTER, "DXGI desktop resource is missing"))?
                .cast()?;
            let mut texture_desc = D3D11_TEXTURE2D_DESC::default();
            desktop_texture.GetDesc(&mut texture_desc);
            texture_desc.Usage = D3D11_USAGE_DEFAULT;
            texture_desc.BindFlags = 0;
            texture_desc.CPUAccessFlags = 0;
            texture_desc.MiscFlags = 0;

            let mut texture = None;
            device.CreateTexture2D(&texture_desc, None, Some(&mut texture))?;
            let texture =
                texture.ok_or_else(|| Error::new(E_POINTER, "Frame texture is missing"))?;
            context.CopyResource(&texture, &desktop_texture);
            context.Flush();

            let bounds = output_desc.DesktopCoordinates;
            Ok(CapturedFrame {
                gpu_name,
                monitor_width: (bounds.right - bounds.left) as u32,
                monitor_height: (bounds.bottom - bounds.top) as u32,
                texture,
                texture_desc,
                source_name: wide_name(&output_desc.DeviceName),
            })
        })();
        let release = duplication.ReleaseFrame();
        let frame = frame?;
        release?;
        Ok(frame)
    }
}

fn find_output(
    source_name: Option<&str>,
) -> Result<(IDXGIAdapter1, IDXGIOutput1, DXGI_OUTPUT_DESC)> {
    unsafe {
        // The primary monitor contains the desktop origin.
        let primary = source_name
            .is_none()
            .then(|| MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY));
        let factory: IDXGIFactory1 = CreateDXGIFactory1()?;

        for adapter_index in 0.. {
            let adapter = match factory.EnumAdapters1(adapter_index) {
                Ok(adapter) => adapter,
                Err(error) if error.code() == DXGI_ERROR_NOT_FOUND => break,
                Err(error) => return Err(error),
            };

            for output_index in 0.. {
                let output = match adapter.EnumOutputs(output_index) {
                    Ok(output) => output,
                    Err(error) if error.code() == DXGI_ERROR_NOT_FOUND => break,
                    Err(error) => return Err(error),
                };
                let desc = output.GetDesc()?;
                let matches = match source_name {
                    Some(name) => wide_name(&desc.DeviceName).eq_ignore_ascii_case(name),
                    None => primary == Some(desc.Monitor),
                };
                if desc.AttachedToDesktop.as_bool() && matches {
                    return Ok((adapter, output.cast()?, desc));
                }
            }
        }

        let message = match source_name {
            Some(name) => format!("Active desktop source '{name}' has no attached DXGI output"),
            None => String::from("Primary DXGI output not found"),
        };
        Err(Error::new(DXGI_ERROR_NOT_FOUND, message))
    }
}
