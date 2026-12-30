use crate::capture::CaptureSession;
use crate::encoder::{enumerate_h264_encoders, with_media_foundation};
use crate::video_processor::Nv12Converter;
use std::os::windows::ffi::OsStrExt;
use std::path::Path;
use std::time::{Duration, Instant};
use windows::Win32::Foundation::E_POINTER;
use windows::Win32::Graphics::Direct3D11::{ID3D11Device, ID3D11Multithread, ID3D11Texture2D};
use windows::Win32::Graphics::Dxgi::IDXGIDevice;
use windows::Win32::Media::MediaFoundation::{
    IMF2DBuffer, IMFAttributes, IMFByteStream, IMFMediaType, MF_ACCESSMODE_WRITE,
    MF_E_TOPO_CODEC_NOT_FOUND, MF_FILEFLAGS_NONE, MF_MT_AVG_BITRATE, MF_MT_FRAME_RATE,
    MF_MT_FRAME_SIZE, MF_MT_INTERLACE_MODE, MF_MT_MAJOR_TYPE, MF_MT_MPEG2_PROFILE,
    MF_MT_PIXEL_ASPECT_RATIO, MF_MT_SUBTYPE, MF_MT_TRANSFER_FUNCTION, MF_MT_VIDEO_NOMINAL_RANGE,
    MF_MT_VIDEO_PRIMARIES, MF_MT_YUV_MATRIX, MF_OPENMODE_FAIL_IF_EXIST,
    MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS, MF_SINK_WRITER_D3D_MANAGER,
    MF_TRANSCODE_CONTAINERTYPE, MFCreateAttributes, MFCreateDXGIDeviceManager,
    MFCreateDXGISurfaceBuffer, MFCreateFile, MFCreateMediaType, MFCreateSample,
    MFCreateSinkWriterFromURL, MFMediaType_Video, MFNominalRange_16_235,
    MFTranscodeContainerType_MPEG4, MFVideoFormat_H264, MFVideoFormat_NV12,
    MFVideoInterlace_Progressive, MFVideoPrimaries_BT709, MFVideoTransFunc_709,
    MFVideoTransferMatrix_BT709, eAVEncH264VProfile_Main,
};
use windows::core::{Error, GUID, Interface, PCWSTR, Result};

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
        let dxgi_device: IDXGIDevice = device.cast()?;
        let adapter = dxgi_device.GetAdapter()?.GetDesc()?;
        let encoders = enumerate_h264_encoders(Some(adapter.AdapterLuid)).map_err(|error| {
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
        let _ = device
            .cast::<ID3D11Multithread>()?
            .SetMultithreadProtected(true);
        let mut token = 0;
        let mut manager = None;
        MFCreateDXGIDeviceManager(&mut token, &mut manager)?;
        let manager =
            manager.ok_or_else(|| Error::new(E_POINTER, "Missing DXGI device manager"))?;
        manager.ResetDevice(device, token)?;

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
        let output = video_type(&MFVideoFormat_H264)?;
        output.SetUINT32(&MF_MT_AVG_BITRATE, BITRATE)?;
        output.SetUINT32(&MF_MT_MPEG2_PROFILE, eAVEncH264VProfile_Main.0 as u32)?;
        let stream = writer.AddStream(&output)?;
        writer
            .SetInputMediaType(stream, &video_type(&MFVideoFormat_NV12)?, None)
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
            let buffer = MFCreateDXGISurfaceBuffer(&ID3D11Texture2D::IID, &texture, 0, false)?;
            buffer.SetCurrentLength(buffer.cast::<IMF2DBuffer>()?.GetContiguousLength()?)?;
            let sample = MFCreateSample()?;
            sample.AddBuffer(&buffer)?;
            let timestamp = |index: u32| i64::from(index) * 10_000_000 / i64::from(FPS);
            sample.SetSampleTime(timestamp(frame))?;
            sample.SetSampleDuration(timestamp(frame + 1) - timestamp(frame))?;
            writer
                .WriteSample(stream, &sample)
                .map_err(|error| stage("Encode NV12 frame", error))?;
        }
        writer
            .Finalize()
            .map_err(|error| stage("Finalize MP4", error))
    }
}

fn video_type(subtype: &GUID) -> Result<IMFMediaType> {
    unsafe {
        let media_type = MFCreateMediaType()?;
        media_type.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
        media_type.SetGUID(&MF_MT_SUBTYPE, subtype)?;
        media_type.SetUINT64(
            &MF_MT_FRAME_SIZE,
            (u64::from(WIDTH) << 32) | u64::from(HEIGHT),
        )?;
        media_type.SetUINT64(&MF_MT_FRAME_RATE, (u64::from(FPS) << 32) | 1)?;
        media_type.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, (1 << 32) | 1)?;
        media_type.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)?;
        media_type.SetUINT32(&MF_MT_YUV_MATRIX, MFVideoTransferMatrix_BT709.0 as u32)?;
        media_type.SetUINT32(&MF_MT_VIDEO_PRIMARIES, MFVideoPrimaries_BT709.0 as u32)?;
        media_type.SetUINT32(&MF_MT_TRANSFER_FUNCTION, MFVideoTransFunc_709.0 as u32)?;
        media_type.SetUINT32(&MF_MT_VIDEO_NOMINAL_RANGE, MFNominalRange_16_235.0 as u32)?;
        Ok(media_type)
    }
}

fn stage(operation: &str, error: Error) -> Error {
    Error::new(error.code(), format!("{operation}: {}", error.message()))
}
