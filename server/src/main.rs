#[cfg(windows)]
mod capture;

#[cfg(windows)]
fn main() -> std::process::ExitCode {
    use capture::{CapturedFrame, capture_primary_frame};
    use std::process::ExitCode;
    use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;

    let CapturedFrame {
        gpu_name,
        monitor_width,
        monitor_height,
        texture: _texture,
        texture_desc,
    } = match capture_primary_frame() {
        Ok(frame) => frame,
        Err(error) => {
            eprintln!("DXGI capture failed: {error}");
            return ExitCode::FAILURE;
        }
    };

    let width = texture_desc.Width;
    let height = texture_desc.Height;
    println!("GPU: {gpu_name}");
    println!("Primary monitor: {monitor_width}x{monitor_height}");
    if texture_desc.Format == DXGI_FORMAT_B8G8R8A8_UNORM {
        let pixel_bytes = u64::from(width) * u64::from(height) * 4;
        println!("Captured frame: {width}x{height} BGRA8 ({pixel_bytes} bytes of pixel data)");
    } else {
        println!(
            "Captured frame: {width}x{height} (DXGI format {})",
            texture_desc.Format.0
        );
    }
    ExitCode::SUCCESS
}

#[cfg(not(windows))]
fn main() -> std::process::ExitCode {
    eprintln!("DXGI screen capture requires Windows.");
    std::process::ExitCode::FAILURE
}
