use std::mem::ManuallyDrop;
use windows::Win32::Foundation::{E_INVALIDARG, E_POINTER, RECT};
use windows::Win32::Graphics::Direct3D11::{
    D3D11_BIND_RENDER_TARGET, D3D11_TEXTURE2D_DESC, D3D11_USAGE_DEFAULT,
    D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE, D3D11_VIDEO_PROCESSOR_CONTENT_DESC,
    D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC, D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC,
    D3D11_VIDEO_PROCESSOR_STREAM, D3D11_VIDEO_USAGE_PLAYBACK_NORMAL,
    D3D11_VPIV_DIMENSION_TEXTURE2D, D3D11_VPOV_DIMENSION_TEXTURE2D, ID3D11Device,
    ID3D11DeviceContext, ID3D11Texture2D, ID3D11VideoContext1, ID3D11VideoDevice,
    ID3D11VideoProcessor, ID3D11VideoProcessorEnumerator, ID3D11VideoProcessorInputView,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_COLOR_SPACE_RGB_FULL_G22_NONE_P709, DXGI_COLOR_SPACE_YCBCR_STUDIO_G22_LEFT_P709,
    DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_NV12, DXGI_RATIONAL, DXGI_SAMPLE_DESC,
};
use windows::core::{Error, Interface, Result};

pub struct Nv12Converter {
    device: ID3D11Device,
    video_device: ID3D11VideoDevice,
    context: ID3D11VideoContext1,
    enumerator: ID3D11VideoProcessorEnumerator,
    processor: ID3D11VideoProcessor,
    input_view: ID3D11VideoProcessorInputView,
    output_desc: D3D11_TEXTURE2D_DESC,
}

impl Nv12Converter {
    pub fn new(
        device: &ID3D11Device,
        context: &ID3D11DeviceContext,
        bgra: &ID3D11Texture2D,
        width: u32,
        height: u32,
        fps: u32,
    ) -> Result<Self> {
        let mut input_desc = D3D11_TEXTURE2D_DESC::default();
        unsafe { bgra.GetDesc(&mut input_desc) };
        if input_desc.Format != DXGI_FORMAT_B8G8R8A8_UNORM {
            return Err(Error::new(E_INVALIDARG, "Expected a BGRA8 desktop texture"));
        }
        let frame_rate = DXGI_RATIONAL {
            Numerator: fps,
            Denominator: 1,
        };
        let content = D3D11_VIDEO_PROCESSOR_CONTENT_DESC {
            InputFrameFormat: D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
            InputWidth: input_desc.Width,
            InputHeight: input_desc.Height,
            InputFrameRate: frame_rate,
            OutputWidth: width,
            OutputHeight: height,
            OutputFrameRate: frame_rate,
            Usage: D3D11_VIDEO_USAGE_PLAYBACK_NORMAL,
        };
        let video_device: ID3D11VideoDevice = device.cast()?;
        let context: ID3D11VideoContext1 = context.cast()?;
        unsafe {
            let enumerator = video_device.CreateVideoProcessorEnumerator(&content)?;
            let processor = video_device.CreateVideoProcessor(&enumerator, 0)?;
            let mut input_view = None;
            video_device.CreateVideoProcessorInputView(
                bgra,
                &enumerator,
                &D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC {
                    ViewDimension: D3D11_VPIV_DIMENSION_TEXTURE2D,
                    ..Default::default()
                },
                Some(&mut input_view),
            )?;
            let input_view =
                input_view.ok_or_else(|| Error::new(E_POINTER, "Missing BGRA input view"))?;

            let target = RECT {
                right: width as i32,
                bottom: height as i32,
                ..Default::default()
            };
            let scale = (f64::from(width) / f64::from(input_desc.Width))
                .min(f64::from(height) / f64::from(input_desc.Height));
            let fitted_width = ((f64::from(input_desc.Width) * scale) as i32).max(2) & !1;
            let fitted_height = ((f64::from(input_desc.Height) * scale) as i32).max(2) & !1;
            let left = ((target.right - fitted_width) / 2) & !1;
            let top = ((target.bottom - fitted_height) / 2) & !1;
            let dest = RECT {
                left,
                top,
                right: left + fitted_width,
                bottom: top + fitted_height,
            };
            context.VideoProcessorSetOutputTargetRect(&processor, true, Some(&target));
            context.VideoProcessorSetStreamDestRect(&processor, 0, true, Some(&dest));
            context.VideoProcessorSetStreamAutoProcessingMode(&processor, 0, false);
            context.VideoProcessorSetStreamColorSpace1(
                &processor,
                0,
                DXGI_COLOR_SPACE_RGB_FULL_G22_NONE_P709,
            );
            context.VideoProcessorSetOutputColorSpace1(
                &processor,
                DXGI_COLOR_SPACE_YCBCR_STUDIO_G22_LEFT_P709,
            );

            Ok(Self {
                device: device.clone(),
                video_device,
                context,
                enumerator,
                processor,
                input_view,
                output_desc: D3D11_TEXTURE2D_DESC {
                    Width: width,
                    Height: height,
                    MipLevels: 1,
                    ArraySize: 1,
                    Format: DXGI_FORMAT_NV12,
                    SampleDesc: DXGI_SAMPLE_DESC {
                        Count: 1,
                        Quality: 0,
                    },
                    Usage: D3D11_USAGE_DEFAULT,
                    BindFlags: D3D11_BIND_RENDER_TARGET.0 as u32,
                    ..Default::default()
                },
            })
        }
    }

    pub fn convert(&self) -> Result<ID3D11Texture2D> {
        // Media Foundation may still hold previously submitted surfaces.
        let mut texture = None;
        let mut view = None;
        unsafe {
            self.device
                .CreateTexture2D(&self.output_desc, None, Some(&mut texture))?;
            let texture = texture.ok_or_else(|| Error::new(E_POINTER, "Missing NV12 texture"))?;
            self.video_device.CreateVideoProcessorOutputView(
                &texture,
                &self.enumerator,
                &D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC {
                    ViewDimension: D3D11_VPOV_DIMENSION_TEXTURE2D,
                    ..Default::default()
                },
                Some(&mut view),
            )?;
            let view = view.ok_or_else(|| Error::new(E_POINTER, "Missing NV12 output view"))?;
            let mut stream = D3D11_VIDEO_PROCESSOR_STREAM {
                Enable: true.into(),
                pInputSurface: ManuallyDrop::new(Some(self.input_view.clone())),
                ..Default::default()
            };
            let result = self.context.VideoProcessorBlt(
                &self.processor,
                &view,
                0,
                std::slice::from_ref(&stream),
            );
            ManuallyDrop::drop(&mut stream.pInputSurface);
            result?;
            Ok(texture)
        }
    }
}
