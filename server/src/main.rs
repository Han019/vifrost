#[cfg(windows)]
mod capture;
#[cfg(windows)]
mod display;
#[cfg(windows)]
mod encoder;
#[cfg(windows)]
mod live_h264;
#[cfg(windows)]
mod mf_video;
#[cfg(windows)]
mod recording;
#[cfg(windows)]
mod streaming;
#[cfg(windows)]
mod video_processor;

#[cfg(windows)]
fn main() -> std::process::ExitCode {
    use std::net::SocketAddr;
    use std::num::NonZeroU32;
    use std::path::Path;
    use std::process::ExitCode;
    use std::time::Duration;
    use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;

    const USAGE: &str = "Usage: server [--display <name>] [--benchmark-seconds <positive integer>]\n       server [--display <name>] --record <output.mp4>\n       server [--display <name>] --stream <IP:port>\n       server --list-encoders";
    let args: Vec<_> = std::env::args().skip(1).collect();
    match args.as_slice() {
        [flag] if flag == "--help" || flag == "-h" => {
            println!("{USAGE}");
            return ExitCode::SUCCESS;
        }
        [flag] if flag == "--list-encoders" => {
            return match encoder::list_h264_encoders() {
                Ok(encoders) => {
                    println!(
                        "Media Foundation hardware H.264 encoders: {}",
                        encoders.len()
                    );
                    for name in encoders {
                        println!("- {name}");
                    }
                    ExitCode::SUCCESS
                }
                Err(error) => {
                    eprintln!("Encoder enumeration failed: {error}");
                    ExitCode::FAILURE
                }
            };
        }
        _ => {}
    }

    let mut args = args.into_iter();
    let mut display_name = None;
    let mut benchmark_duration = None;
    let mut recording_path = None;
    let mut stream_address = None;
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
            "--record" if recording_path.is_none() => {
                let Some(path) = args.next().filter(|path| {
                    !path.starts_with("--")
                        && Path::new(path)
                            .extension()
                            .is_some_and(|extension| extension.eq_ignore_ascii_case("mp4"))
                }) else {
                    eprintln!("{USAGE}");
                    return ExitCode::from(2);
                };
                recording_path = Some(path);
            }
            "--stream" if stream_address.is_none() => {
                let Some(address) = args
                    .next()
                    .and_then(|value| value.parse::<SocketAddr>().ok())
                else {
                    eprintln!("{USAGE}");
                    return ExitCode::from(2);
                };
                stream_address = Some(address);
            }
            _ => {
                eprintln!("{USAGE}");
                return ExitCode::from(2);
            }
        }
    }

    let selected_modes = [
        benchmark_duration.is_some(),
        recording_path.is_some(),
        stream_address.is_some(),
    ];
    if selected_modes
        .into_iter()
        .filter(|selected| *selected)
        .count()
        > 1
    {
        eprintln!("{USAGE}");
        return ExitCode::from(2);
    }
    if let Some(address) = stream_address {
        return match streaming::serve(address, display_name) {
            Ok(()) => ExitCode::SUCCESS,
            Err(error) => {
                eprintln!("WebRTC streaming failed: {error}");
                ExitCode::FAILURE
            }
        };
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
    let result = capture::capture_display(display, recording_path.is_some(), |session| {
        match benchmark_duration {
            Some(duration) => session.benchmark(duration).map(Some),
            None => session.capture_snapshot().map(|()| None),
        }
    });
    let (mut session, display, benchmark) = match result {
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
    if let Some(path) = recording_path {
        return match recording::record_clip(&mut session, Path::new(&path)) {
            Ok(()) => {
                println!("Saved H.264 video: {path}");
                ExitCode::SUCCESS
            }
            Err(error) => {
                eprintln!("H.264 recording failed: {error}");
                ExitCode::FAILURE
            }
        };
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
