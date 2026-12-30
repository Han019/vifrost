#[cfg(windows)]
mod capture;
#[cfg(windows)]
mod display;

#[cfg(windows)]
fn main() -> std::process::ExitCode {
    use std::num::NonZeroU32;
    use std::process::ExitCode;
    use std::time::Duration;
    use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;

    const USAGE: &str = "Usage: server [--display <name>] [--benchmark-seconds <positive integer>]";
    let mut args = std::env::args().skip(1).peekable();
    if args
        .peek()
        .is_some_and(|arg| arg == "--help" || arg == "-h")
    {
        args.next();
        if args.next().is_none() {
            println!("{USAGE}");
            return ExitCode::SUCCESS;
        }
        eprintln!("{USAGE}");
        return ExitCode::from(2);
    }

    let mut display_name = None;
    let mut benchmark_duration = None;
    while let Some(flag) = args.next() {
        match flag.as_str() {
            "--display" if display_name.is_none() => {
                let Some(name) = args
                    .next()
                    .filter(|name| !name.trim().is_empty() && !name.starts_with("--"))
                else {
                    eprintln!("{USAGE}");
                    return ExitCode::from(2);
                };
                display_name = Some(name);
            }
            "--benchmark-seconds" if benchmark_duration.is_none() => {
                let Some(seconds) = args
                    .next()
                    .and_then(|value| value.parse::<NonZeroU32>().ok())
                else {
                    eprintln!("{USAGE}");
                    return ExitCode::from(2);
                };
                benchmark_duration = Some(Duration::from_secs(u64::from(seconds.get())));
            }
            _ => {
                eprintln!("{USAGE}");
                return ExitCode::from(2);
            }
        }
    }

    let display = match display_name
        .as_deref()
        .map(display::find_display)
        .transpose()
    {
        Ok(display) => display,
        Err(error) => {
            eprintln!("Display selection failed: {error}");
            return ExitCode::FAILURE;
        }
    };
    let result = capture::capture_display(display, |session| match benchmark_duration {
        Some(duration) => session.benchmark(duration).map(Some),
        None => session.capture_snapshot().map(|()| None),
    });
    let (session, display, benchmark) = match result {
        Ok(result) => result,
        Err(error) => {
            eprintln!("DXGI capture failed: {error}");
            return ExitCode::FAILURE;
        }
    };
    let gpu_name = &session.gpu_name;
    let monitor_width = session.monitor_width;
    let monitor_height = session.monitor_height;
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
    if let Some(stats) = benchmark {
        let elapsed = stats.elapsed.as_secs_f64();
        println!("Benchmark duration: {elapsed:.3} s");
        println!("Captured desktop frames: {}", stats.frames);
        println!("Capture FPS: {:.2}", stats.frames as f64 / elapsed);
        if let Some((p50, p95)) = stats.frame_intervals_ms {
            println!("Desktop frame interval: P50 {p50:.3} ms, P95 {p95:.3} ms");
        } else {
            println!("Desktop frame interval: unavailable (fewer than two frames)");
        }
        println!("Coalesced desktop updates: {}", stats.coalesced_frames);
        println!("Acquire timeouts: {}", stats.timeouts);
        return ExitCode::SUCCESS;
    }
    let texture_desc = session
        .texture_desc()
        .expect("snapshot texture initialized");
    let width = texture_desc.Width;
    let height = texture_desc.Height;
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
