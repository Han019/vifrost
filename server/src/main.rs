#[cfg(windows)]
mod capture;
#[cfg(windows)]
mod display;

#[cfg(windows)]
fn main() -> std::process::ExitCode {
    use capture::{CapturedFrame, capture_default_frame, capture_frame};
    use std::process::ExitCode;
    use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;

    let args: Vec<String> = std::env::args().skip(1).collect();
    let result = match args.as_slice() {
        [] => capture_default_frame(),
        [help] if help == "--help" || help == "-h" => {
            println!("Usage: server [--display <name>]");
            return ExitCode::SUCCESS;
        }
        [flag, name] if flag == "--display" && !name.trim().is_empty() => {
            match display::find_display(name) {
                Ok(display) => {
                    capture_frame(Some(&display.source_name)).map(|frame| (frame, Some(display)))
                }
                Err(error) => {
                    eprintln!("Display selection failed: {error}");
                    return ExitCode::FAILURE;
                }
            }
        }
        _ => {
            eprintln!("Usage: server [--display <name>]");
            return ExitCode::from(2);
        }
    };

    let (frame, display) = match result {
        Ok(result) => result,
        Err(error) => {
            eprintln!("DXGI capture failed: {error}");
            return ExitCode::FAILURE;
        }
    };
    let CapturedFrame {
        gpu_name,
        monitor_width,
        monitor_height,
        texture: _texture,
        texture_desc,
        ..
    } = frame;

    let width = texture_desc.Width;
    let height = texture_desc.Height;
    println!("GPU: {gpu_name}");
    if let Some(display) = display {
        let name = display.name;
        print!("Display: {name} ({monitor_width}x{monitor_height}");
        if let Some(refresh_hz) = display.refresh_hz {
            print!(" @ {refresh_hz:.2} Hz");
        }
        println!(")");
    } else {
        println!("Primary monitor: {monitor_width}x{monitor_height}");
    }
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
