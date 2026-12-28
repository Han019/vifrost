//윈도우 한 프레임을 캡쳐해 가져오는 함수
use windows::Win32::Foundation::{E_POINTER, HMODULE, POINT};
use windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_UNKNOWN;
use windows::Win32::Graphics::Direct3D11::{
    D3D11_CREATE_DEVICE_FLAG, D3D11_SDK_VERSION, D3D11_TEXTURE2D_DESC, D3D11_USAGE_DEFAULT,
    D3D11CreateDevice, ID3D11Texture2D,
};
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory1, DXGI_ERROR_NOT_FOUND, DXGI_OUTDUPL_FRAME_INFO, DXGI_OUTPUT_DESC,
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
}

/// Captures one frame from the primary monitor into an independently owned GPU texture.
pub fn capture_primary_frame() -> Result<CapturedFrame> {
    let (adapter, output, output_desc) = find_primary_output()?;

    // The device must use the adapter that owns the selected output.
    unsafe {
        let adapter_desc = adapter.GetDesc1()?;
        let gpu_name = String::from_utf16_lossy(
            adapter_desc
                .Description
                .split(|&unit| unit == 0)
                .next()
                .unwrap_or_default(),
        );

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
        let duplication = output.DuplicateOutput(&device)?;

        let mut frame_info = DXGI_OUTDUPL_FRAME_INFO::default();
        let mut resource = None;
        duplication.AcquireNextFrame(3000, &mut frame_info, &mut resource)?;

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
            })
        })();
        let release = duplication.ReleaseFrame();
        let frame = frame?;
        release?;
        Ok(frame)
    }
}

fn find_primary_output() -> Result<(IDXGIAdapter1, IDXGIOutput1, DXGI_OUTPUT_DESC)> {
    // The primary monitor contains the desktop origin.
    unsafe {
        let primary = MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY);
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
                if desc.AttachedToDesktop.as_bool() && desc.Monitor == primary {
                    return Ok((adapter, output.cast()?, desc));
                }
            }
        }

        Err(Error::new(
            DXGI_ERROR_NOT_FOUND,
            "Primary DXGI output not found",
        ))
    }
}
