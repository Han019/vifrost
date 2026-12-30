use crate::display::{Display, find_display, wide_name};
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{E_POINTER, HMODULE, POINT};
use windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_UNKNOWN;
use windows::Win32::Graphics::Direct3D11::{
    D3D11_CREATE_DEVICE_FLAG, D3D11_CREATE_DEVICE_VIDEO_SUPPORT, D3D11_SDK_VERSION,
    D3D11_TEXTURE2D_DESC, D3D11_USAGE_DEFAULT, D3D11CreateDevice, ID3D11Device,
    ID3D11DeviceContext, ID3D11Texture2D,
};
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory1, DXGI_ERROR_ACCESS_LOST, DXGI_ERROR_DEVICE_REMOVED, DXGI_ERROR_DEVICE_RESET,
    DXGI_ERROR_NOT_FOUND, DXGI_ERROR_UNSUPPORTED, DXGI_ERROR_WAIT_TIMEOUT, DXGI_OUTDUPL_FRAME_INFO,
    DXGI_OUTPUT_DESC, IDXGIAdapter1, IDXGIFactory1, IDXGIOutput1, IDXGIOutputDuplication,
};
use windows::Win32::Graphics::Gdi::{MONITOR_DEFAULTTOPRIMARY, MonitorFromPoint};
use windows::Win32::System::Performance::QueryPerformanceFrequency;
use windows::core::{Error, Interface, Result};

pub struct CaptureSession {
    pub gpu_name: String,
    pub monitor_width: u32,
    pub monitor_height: u32,
    source_name: String,
    device: ID3D11Device,
    context: ID3D11DeviceContext,
    duplication: IDXGIOutputDuplication,
    texture: Option<(ID3D11Texture2D, D3D11_TEXTURE2D_DESC)>,
}

pub struct BenchmarkStats {
    pub elapsed: Duration,
    pub frames: u64,
    pub coalesced_frames: u64,
    pub timeouts: u64,
    pub frame_intervals_ms: Option<(f64, f64)>,
}

pub fn capture_display<T>(
    display: Option<Display>,
    video_support: bool,
    mut capture: impl FnMut(&mut CaptureSession) -> Result<T>,
) -> Result<(CaptureSession, Option<Display>, T)> {
    const VIRTUAL_DISPLAY_NAME: &str = "Vifrost";
    let mut run = |source_name: Option<&str>| -> Result<(CaptureSession, T)> {
        let mut session = CaptureSession::open(source_name, video_support)?;
        let result = capture(&mut session)?;
        Ok((session, result))
    };

    if let Some(display) = display {
        let (session, result) = run(Some(&display.source_name))?;
        return Ok((session, Some(display), result));
    }

    match run(None) {
        Ok((session, result)) => {
            // Windows can promote the virtual display to primary before capture starts.
            let display = find_display(VIRTUAL_DISPLAY_NAME).ok().filter(|display| {
                display
                    .source_name
                    .eq_ignore_ascii_case(&session.source_name)
            });
            Ok((session, display, result))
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
                let (session, result) = run(Some(&display.source_name))?;
                Ok((session, Some(display), result))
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

impl CaptureSession {
    fn open(source_name: Option<&str>, video_support: bool) -> Result<Self> {
        let (adapter, output, output_desc) = find_output(source_name)?;

        // The device must use the adapter that owns the selected output.
        unsafe {
            let adapter_desc = adapter.GetDesc1()?;
            let gpu_name = wide_name(&adapter_desc.Description);

            let mut device = None;
            let mut context = None;
            let flags = if video_support {
                D3D11_CREATE_DEVICE_VIDEO_SUPPORT
            } else {
                D3D11_CREATE_DEVICE_FLAG::default()
            };
            D3D11CreateDevice(
                &adapter,
                D3D_DRIVER_TYPE_UNKNOWN,
                HMODULE::default(),
                flags,
                None,
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                Some(&mut context),
            )?;
            let device = device.ok_or_else(|| Error::new(E_POINTER, "D3D11 device is missing"))?;
            let context =
                context.ok_or_else(|| Error::new(E_POINTER, "D3D11 context is missing"))?;
            let duplication = output.DuplicateOutput(&device).map_err(|error| {
                Error::new(
                    error.code(),
                    format!("DuplicateOutput failed: {}", error.message()),
                )
            })?;

            let bounds = output_desc.DesktopCoordinates;
            Ok(Self {
                gpu_name,
                monitor_width: (bounds.right - bounds.left) as u32,
                monitor_height: (bounds.bottom - bounds.top) as u32,
                source_name: wide_name(&output_desc.DeviceName),
                device,
                context,
                duplication,
                texture: None,
            })
        }
    }

    pub fn capture_snapshot(&mut self) -> Result<()> {
        self.acquire(3000, true)?.map(|_| ()).ok_or_else(|| {
            Error::new(
                DXGI_ERROR_WAIT_TIMEOUT,
                "AcquireNextFrame timed out waiting for a frame",
            )
        })
    }

    pub fn texture_desc(&self) -> Option<&D3D11_TEXTURE2D_DESC> {
        self.texture.as_ref().map(|(_, desc)| desc)
    }

    pub fn video_resources(&self) -> (&ID3D11Device, &ID3D11DeviceContext, &ID3D11Texture2D) {
        let (texture, _) = self.texture.as_ref().expect("snapshot texture initialized");
        (&self.device, &self.context, texture)
    }

    pub fn refresh_video_frame(&mut self) -> Result<()> {
        self.acquire(0, false)?;
        Ok(())
    }

    pub fn benchmark(&mut self, duration: Duration) -> Result<BenchmarkStats> {
        let mut counter_frequency = 0;
        unsafe { QueryPerformanceFrequency(&mut counter_frequency)? };

        let mut frames = 0;
        let mut coalesced_frames = 0;
        let mut timeouts = 0;
        let mut previous_present = None;
        let mut intervals = Vec::new();
        let start = Instant::now();
        loop {
            let remaining = duration.saturating_sub(start.elapsed());
            if remaining.is_zero() {
                break;
            }
            let timeout_ms = remaining.as_millis().clamp(1, 100) as u32;
            let Some(info) = self.acquire(timeout_ms, false)? else {
                timeouts += 1;
                continue;
            };
            if info.LastPresentTime == 0 {
                continue;
            }

            frames += 1;
            coalesced_frames += u64::from(info.AccumulatedFrames.saturating_sub(1));
            if let Some(previous) = previous_present.replace(info.LastPresentTime) {
                intervals.push(info.LastPresentTime - previous);
            }
        }
        let elapsed = start.elapsed();

        intervals.sort_unstable();
        let frame_intervals_ms = (!intervals.is_empty()).then(|| {
            let percentile_ms = |percent: usize| {
                let rank = (intervals.len() * percent).div_ceil(100);
                intervals[rank - 1] as f64 * 1000.0 / counter_frequency as f64
            };
            (percentile_ms(50), percentile_ms(95))
        });
        Ok(BenchmarkStats {
            elapsed,
            frames,
            coalesced_frames,
            timeouts,
            frame_intervals_ms,
        })
    }

    fn acquire(
        &mut self,
        timeout_ms: u32,
        copy_pointer_updates: bool,
    ) -> Result<Option<DXGI_OUTDUPL_FRAME_INFO>> {
        let mut frame_info = DXGI_OUTDUPL_FRAME_INFO::default();
        let mut resource = None;
        let acquired = unsafe {
            self.duplication
                .AcquireNextFrame(timeout_ms, &mut frame_info, &mut resource)
        };
        match acquired {
            Ok(()) => {}
            Err(error) if error.code() == DXGI_ERROR_WAIT_TIMEOUT => return Ok(None),
            Err(error) => {
                return Err(Error::new(
                    error.code(),
                    format!("AcquireNextFrame failed: {}", error.message()),
                ));
            }
        }

        // Keep ReleaseFrame on the error path as well as the success path.
        let copy = if copy_pointer_updates || frame_info.LastPresentTime != 0 {
            resource
                .ok_or_else(|| Error::new(E_POINTER, "DXGI desktop resource is missing"))
                .and_then(|resource| self.copy_texture(&resource.cast()?))
        } else {
            Ok(())
        };
        let release = unsafe { self.duplication.ReleaseFrame() };
        copy?;
        release?;
        Ok(Some(frame_info))
    }

    fn copy_texture(&mut self, desktop_texture: &ID3D11Texture2D) -> Result<()> {
        unsafe {
            if self.texture.is_none() {
                let mut texture_desc = D3D11_TEXTURE2D_DESC::default();
                desktop_texture.GetDesc(&mut texture_desc);
                texture_desc.Usage = D3D11_USAGE_DEFAULT;
                texture_desc.BindFlags = 0;
                texture_desc.CPUAccessFlags = 0;
                texture_desc.MiscFlags = 0;

                let mut texture = None;
                self.device
                    .CreateTexture2D(&texture_desc, None, Some(&mut texture))?;
                let texture =
                    texture.ok_or_else(|| Error::new(E_POINTER, "Frame texture is missing"))?;
                self.texture = Some((texture, texture_desc));
            }
            let (texture, _) = self.texture.as_ref().expect("capture texture initialized");
            self.context.CopyResource(texture, desktop_texture);
            self.context.Flush();
        }
        Ok(())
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
