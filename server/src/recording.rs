use crate::capture::CaptureSession;
use crate::encoder::{enumerate_h264_encoders, with_media_foundation};
use crate::mf_video::{adapter_luid, device_manager, nv12_sample, video_type};
use crate::video_processor::Nv12Converter;
use std::os::windows::ffi::OsStrExt;
use std::path::Path;
use std::time::{Duration, Instant};
use windows::Win32::Foundation::E_POINTER;
use windows::Win32::Graphics::Direct3D11::ID3D11Device;
use windows::Win32::Media::MediaFoundation::{
    IMFAttributes, IMFByteStream, MF_ACCESSMODE_WRITE, MF_E_TOPO_CODEC_NOT_FOUND,
    MF_FILEFLAGS_NONE, MF_MT_AVG_BITRATE, MF_MT_MPEG2_PROFILE, MF_OPENMODE_FAIL_IF_EXIST,
    MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS, MF_SINK_WRITER_D3D_MANAGER,
    MF_TRANSCODE_CONTAINERTYPE, MFCreateAttributes, MFCreateFile, MFCreateSinkWriterFromURL,
    MFTranscodeContainerType_MPEG4, MFVideoFormat_H264, MFVideoFormat_NV12,
    eAVEncH264VProfile_Main,
};
use windows::core::{Error, GUID, PCWSTR, Result};

const WIDTH: u32 = 1920;
const HEIGHT: u32 = 1080;
const FPS: u32 = 30;
const SECONDS: u32 = 3;
const BITRATE: u32 = 6_000_000;
// Windows SDK mfreadwrite.h. The windows crate does not expose this attribute yet.
const MF_READWRITE_USE_ONLY_HARDWARE_TRANSFORMS: GUID =
    GUID::from_u128(0xf9074427_bf8b_4f69_bbaf_524969056fb6);

pub fn record_clip(session: &mut CaptureSession, path: &Path) -> Result<()> {
    with_media_foundation(|| {
        let (device, context, texture) = session.video_resources();
        let attributes = writer_attributes(device)?;
        let converter = Nv12Converter::new(device, context, texture, WIDTH, HEIGHT, FPS)
            .map_err(|error| stage("BGRA-to-NV12 setup", error))?;
        let filename: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
        let file = unsafe {
            MFCreateFile(
                MF_ACCESSMODE_WRITE,
                MF_OPENMODE_FAIL_IF_EXIST,
                MF_FILEFLAGS_NONE,
                PCWSTR(filename.as_ptr()),
            )
        }
        .map_err(|error| stage("Create MP4 file (output must not exist)", error))?;

        let result = write_clip(session, &converter, &attributes, &file);
        if let Err(error) = result {
            let _ = unsafe { file.Close() };
            drop(file);
            if let Err(cleanup_error) = std::fs::remove_file(path) {
                eprintln!(
                    "Could not remove incomplete video {}: {cleanup_error}",
                    path.display()
                );
            }
            return Err(error);
        }
        Ok(())
    })
}

fn writer_attributes(device: &ID3D11Device) -> Result<IMFAttributes> {
    unsafe {
        let encoders = enumerate_h264_encoders(Some(adapter_luid(device)?)).map_err(|error| {
            stage(
                "Find hardware H.264 encoders for the capture adapter",
                error,
            )
        })?;
        if encoders.is_empty() {
            return Err(Error::new(
                MF_E_TOPO_CODEC_NOT_FOUND,
                "No hardware H.264 encoder is registered for the capture adapter",
            ));
        }
        let manager = device_manager(device)?;

        let mut attributes = None;
        MFCreateAttributes(&mut attributes, 4)?;
        let attributes =
            attributes.ok_or_else(|| Error::new(E_POINTER, "Missing writer attributes"))?;
        attributes.SetUnknown(&MF_SINK_WRITER_D3D_MANAGER, &manager)?;
        attributes.SetUINT32(&MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS, 1)?;
        attributes.SetUINT32(&MF_READWRITE_USE_ONLY_HARDWARE_TRANSFORMS, 1)?;
        attributes.SetGUID(&MF_TRANSCODE_CONTAINERTYPE, &MFTranscodeContainerType_MPEG4)?;
        Ok(attributes)
    }
}

fn write_clip(
    session: &mut CaptureSession,
    converter: &Nv12Converter,
    attributes: &IMFAttributes,
    file: &IMFByteStream,
) -> Result<()> {
    unsafe {
        let writer = MFCreateSinkWriterFromURL(PCWSTR::null(), file, attributes)
            .map_err(|error| stage("Create Media Foundation sink writer", error))?;
        let output = video_type(&MFVideoFormat_H264, WIDTH, HEIGHT, FPS)?;
        output.SetUINT32(&MF_MT_AVG_BITRATE, BITRATE)?;
        output.SetUINT32(&MF_MT_MPEG2_PROFILE, eAVEncH264VProfile_Main.0 as u32)?;
        let stream = writer.AddStream(&output)?;
        writer
            .SetInputMediaType(
                stream,
                &video_type(&MFVideoFormat_NV12, WIDTH, HEIGHT, FPS)?,
                None,
            )
            .map_err(|error| stage("Configure hardware H.264 encoder with NV12 input", error))?;
        writer
            .BeginWriting()
            .map_err(|error| stage("Start H.264 recording", error))?;

        let start = Instant::now();
        for frame in 0..FPS * SECONDS {
            let target = Duration::from_nanos(u64::from(frame) * 1_000_000_000 / u64::from(FPS));
            std::thread::sleep(target.saturating_sub(start.elapsed()));
            session.refresh_video_frame()?;
            let texture = converter
                .convert()
                .map_err(|error| stage("Convert BGRA to NV12", error))?;
            let sample = nv12_sample(&texture, u64::from(frame), FPS)?;
            writer
                .WriteSample(stream, &sample)
                .map_err(|error| stage("Encode NV12 frame", error))?;
        }
        writer
            .Finalize()
            .map_err(|error| stage("Finalize MP4", error))
    }
}

fn stage(operation: &str, error: Error) -> Error {
    Error::new(error.code(), format!("{operation}: {}", error.message()))
}
