use crate::capture::CaptureSession;
use crate::encoder::{hardware_h264_activations, with_media_foundation};
use crate::mf_video::{adapter_luid, device_manager, nv12_sample, video_type};
use crate::video_processor::Nv12Converter;
use std::mem::ManuallyDrop;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};
use tokio::sync::mpsc::Sender;
use windows::Win32::Foundation::{E_NOTIMPL, E_POINTER};
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::Variant::{VARIANT, VARIANT_0, VARIANT_0_0, VARIANT_0_0_0, VT_UI4};
use windows::core::{Error, GUID, Interface, Result};

const WIDTH: u32 = 1280;
const HEIGHT: u32 = 720;
const FPS: u32 = 30;
const BITRATE: u32 = 2_500_000;
pub const FRAME_DURATION: Duration = Duration::from_nanos(33_333_334);

pub fn encode(
    mut capture: CaptureSession,
    frames: &Sender<Vec<u8>>,
    keyframe_requested: &AtomicBool,
) -> Result<()> {
    with_media_foundation(|| {
        let (device, context, texture) = capture.video_resources();
        let converter = Nv12Converter::new(device, context, texture, WIDTH, HEIGHT, FPS)?;
        let manager = device_manager(device)?;
        let activations = hardware_h264_activations(Some(adapter_luid(device)?))?;
        let mut result = Err(Error::new(
            MF_E_TOPO_CODEC_NOT_FOUND,
            "No hardware H.264 encoder is registered for the capture adapter",
        ));
        for activation in activations {
            result = Encoder::new(activation, &manager);
            if result.is_ok() {
                break;
            }
        }
        result?.run(&mut capture, &converter, frames, keyframe_requested)
    })
}

struct Encoder {
    transform: IMFTransform,
    activation: IMFActivate,
    input_id: u32,
    output_id: u32,
}

impl Encoder {
    fn new(activation: IMFActivate, manager: &IMFDXGIDeviceManager) -> Result<Self> {
        unsafe {
            let transform = activation.ActivateObject::<IMFTransform>()?;
            let mut encoder = Self {
                transform,
                activation,
                input_id: 0,
                output_id: 0,
            };
            let attributes = encoder.transform.GetAttributes()?;
            attributes.SetUINT32(&MF_TRANSFORM_ASYNC_UNLOCK, 1)?;
            attributes.SetUINT32(&MF_LOW_LATENCY, 1)?;
            if attributes.GetUINT32(&MF_SA_D3D11_AWARE).unwrap_or(0) == 0 {
                return Err(Error::new(
                    MF_E_INVALIDMEDIATYPE,
                    "Hardware H.264 encoder does not accept D3D11 surfaces",
                ));
            }
            encoder
                .transform
                .ProcessMessage(MFT_MESSAGE_SET_D3D_MANAGER, manager.as_raw() as usize)?;

            let mut input = [0];
            let mut output = [0];
            if let Err(error) = encoder.transform.GetStreamIDs(&mut input, &mut output)
                && error.code() != E_NOTIMPL
            {
                return Err(error);
            }
            encoder.input_id = input[0];
            encoder.output_id = output[0];
            let output_type = video_type(&MFVideoFormat_H264, WIDTH, HEIGHT, FPS)?;
            output_type.SetUINT32(&MF_MT_AVG_BITRATE, BITRATE)?;
            output_type.SetUINT32(&MF_MT_MPEG2_PROFILE, eAVEncH264VProfile_Base.0 as u32)?;
            output_type.SetUINT32(&MF_MT_MPEG2_LEVEL, eAVEncH264VLevel3_1.0 as u32)?;
            encoder
                .transform
                .SetOutputType(encoder.output_id, &output_type, 0)?;
            encoder.transform.SetInputType(
                encoder.input_id,
                &video_type(&MFVideoFormat_NV12, WIDTH, HEIGHT, FPS)?,
                0,
            )?;
            Ok(encoder)
        }
    }

    fn run(
        &self,
        capture: &mut CaptureSession,
        converter: &Nv12Converter,
        frames: &Sender<Vec<u8>>,
        keyframe_requested: &AtomicBool,
    ) -> Result<()> {
        unsafe {
            let events: IMFMediaEventGenerator = self.transform.cast()?;
            let codec = self.transform.cast::<ICodecAPI>().ok();
            if let Some(codec) = &codec {
                let _ = set_codec_u32(codec, &CODECAPI_AVEncMPVGOPSize, FPS * 2);
            }
            self.transform
                .ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0)?;
            self.transform
                .ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0)?;

            let mut next_frame = Instant::now();
            let mut last_output = next_frame;
            let mut input_requests = 0usize;
            let mut frame = 0;
            while !frames.is_closed() {
                let mut work_done = false;
                let event = match events.GetEvent(MF_EVENT_FLAG_NO_WAIT) {
                    Ok(event) => Some(event),
                    Err(error) if error.code() == MF_E_NO_EVENTS_AVAILABLE => None,
                    Err(error) => return Err(error),
                };
                if let Some(event) = event {
                    work_done = true;
                    event.GetStatus()?.ok()?;
                    let event_type = event.GetType()?;
                    if event_type == METransformNeedInput.0 as u32 {
                        input_requests += 1;
                    } else if event_type == METransformHaveOutput.0 as u32
                        && let Some(data) = self.read_frame()?
                    {
                        last_output = Instant::now();
                        if frames.blocking_send(data).is_err() {
                            break;
                        }
                    }
                }
                if input_requests > 0 && Instant::now() >= next_frame {
                    work_done = true;
                    if keyframe_requested.swap(false, Ordering::Relaxed)
                        && let Some(codec) = &codec
                    {
                        let _ = set_codec_u32(codec, &CODECAPI_AVEncVideoForceKeyFrame, 1);
                    }
                    capture.refresh_video_frame()?;
                    let sample = nv12_sample(&converter.convert()?, frame, FPS)?;
                    self.transform.ProcessInput(self.input_id, &sample, 0)?;
                    frame += 1;
                    input_requests -= 1;
                    next_frame = (next_frame + FRAME_DURATION).max(Instant::now());
                }
                if last_output.elapsed() > Duration::from_secs(5) {
                    return Err(Error::new(
                        MF_E_INVALID_STREAM_DATA,
                        "Hardware H.264 encoder produced no frames for five seconds",
                    ));
                }
                if !work_done {
                    std::thread::sleep(Duration::from_millis(1));
                }
            }
            Ok(())
        }
    }

    fn read_frame(&self) -> Result<Option<Vec<u8>>> {
        unsafe {
            let info = self.transform.GetOutputStreamInfo(self.output_id)?;
            let driver_allocates = (MFT_OUTPUT_STREAM_PROVIDES_SAMPLES.0
                | MFT_OUTPUT_STREAM_CAN_PROVIDE_SAMPLES.0)
                as u32;
            let provided_sample = if info.dwFlags & driver_allocates == 0 {
                let sample = MFCreateSample()?;
                let buffer =
                    MFCreateAlignedMemoryBuffer(info.cbSize, info.cbAlignment.saturating_sub(1))?;
                sample.AddBuffer(&buffer)?;
                Some(sample)
            } else {
                None
            };
            let mut output = MFT_OUTPUT_DATA_BUFFER {
                dwStreamID: self.output_id,
                pSample: ManuallyDrop::new(provided_sample),
                ..Default::default()
            };
            let result = self
                .transform
                .ProcessOutput(0, std::slice::from_mut(&mut output), &mut 0);
            let sample = ManuallyDrop::take(&mut output.pSample);
            ManuallyDrop::drop(&mut output.pEvents);
            if let Err(error) = result {
                if error.code() == MF_E_TRANSFORM_STREAM_CHANGE {
                    let new_type = self.transform.GetOutputAvailableType(self.output_id, 0)?;
                    self.transform.SetOutputType(self.output_id, &new_type, 0)?;
                    return Ok(None);
                }
                return Err(error);
            }
            if output.dwStatus & MFT_OUTPUT_DATA_BUFFER_NO_SAMPLE.0 as u32
                == MFT_OUTPUT_DATA_BUFFER_NO_SAMPLE.0 as u32
            {
                return Ok(None);
            }
            let sample = sample
                .ok_or_else(|| Error::new(E_POINTER, "H.264 transform returned no sample"))?;
            let buffer = sample.ConvertToContiguousBuffer()?;
            let mut ptr = std::ptr::null_mut();
            let mut len = 0;
            buffer.Lock(&mut ptr, None, Some(&mut len))?;
            let data = if len == 0 || ptr.is_null() {
                Vec::new()
            } else {
                std::slice::from_raw_parts(ptr, len as usize).to_vec()
            };
            buffer.Unlock()?;
            if data.is_empty() {
                return Ok(None);
            }

            let nal_types = data
                .windows(4)
                .filter(|bytes| bytes[..3] == [0, 0, 1])
                .fold(0u32, |types, bytes| types | (1 << (bytes[3] & 31)));
            if nal_types == 0 {
                return Err(Error::new(
                    MF_E_INVALID_STREAM_DATA,
                    "H.264 sample did not use Annex B start codes",
                ));
            }
            let parameter_sets = (1 << 7) | (1 << 8);
            if nal_types & (1 << 5) != 0 && nal_types & parameter_sets != parameter_sets {
                let media_type = self.transform.GetOutputCurrentType(self.output_id)?;
                let size = media_type.GetBlobSize(&MF_MT_MPEG_SEQUENCE_HEADER)?;
                let mut with_headers = vec![0; size as usize];
                media_type.GetBlob(&MF_MT_MPEG_SEQUENCE_HEADER, &mut with_headers, None)?;
                with_headers.extend_from_slice(&data);
                return Ok(Some(with_headers));
            }
            Ok(Some(data))
        }
    }
}

impl Drop for Encoder {
    fn drop(&mut self) {
        unsafe {
            let _ = self
                .transform
                .ProcessMessage(MFT_MESSAGE_NOTIFY_END_OF_STREAM, 0);
            let _ = self.transform.ProcessMessage(MFT_MESSAGE_COMMAND_FLUSH, 0);
            let _ = self
                .transform
                .ProcessMessage(MFT_MESSAGE_NOTIFY_END_STREAMING, 0);
            let _ = self.activation.ShutdownObject();
        }
    }
}

fn set_codec_u32(codec: &ICodecAPI, property: &GUID, value: u32) -> Result<()> {
    let value = VARIANT {
        Anonymous: VARIANT_0 {
            Anonymous: ManuallyDrop::new(VARIANT_0_0 {
                vt: VT_UI4,
                Anonymous: VARIANT_0_0_0 { ulVal: value },
                ..Default::default()
            }),
        },
    };
    unsafe { codec.SetValue(property, &value) }
}
