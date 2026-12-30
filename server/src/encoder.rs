use std::{ptr, slice};
use windows::Win32::Foundation::{E_POINTER, LUID};
use windows::Win32::Media::MediaFoundation::{
    IMFActivate, MF_E_ATTRIBUTENOTFOUND, MF_VERSION, MFCreateAttributes, MFMediaType_Video,
    MFSTARTUP_NOSOCKET, MFShutdown, MFStartup, MFT_CATEGORY_VIDEO_ENCODER, MFT_ENUM_ADAPTER_LUID,
    MFT_ENUM_FLAG_HARDWARE, MFT_FRIENDLY_NAME_Attribute, MFT_REGISTER_TYPE_INFO, MFTEnum2,
    MFVideoFormat_H264,
};
use windows::Win32::System::Com::{
    COINIT_MULTITHREADED, CoInitializeEx, CoTaskMemFree, CoUninitialize,
};
use windows::core::{Error, Result};

pub fn list_h264_encoders() -> Result<Vec<String>> {
    with_media_foundation(|| enumerate_h264_encoders(None))
}

pub fn with_media_foundation<T>(run: impl FnOnce() -> Result<T>) -> Result<T> {
    unsafe {
        CoInitializeEx(None, COINIT_MULTITHREADED).ok()?;
        let result = MFStartup(MF_VERSION, MFSTARTUP_NOSOCKET).and_then(|()| {
            let result = run();
            let shutdown = MFShutdown();
            result.and_then(|value| shutdown.map(|()| value))
        });
        CoUninitialize();
        result
    }
}

pub fn enumerate_h264_encoders(adapter: Option<LUID>) -> Result<Vec<String>> {
    hardware_h264_activations(adapter)?
        .iter()
        .map(encoder_name)
        .collect()
}

pub fn hardware_h264_activations(adapter: Option<LUID>) -> Result<Vec<IMFActivate>> {
    let output_type = MFT_REGISTER_TYPE_INFO {
        guidMajorType: MFMediaType_Video,
        guidSubtype: MFVideoFormat_H264,
    };
    let mut activations = ptr::null_mut();
    let mut count = 0;

    unsafe {
        let mut attributes = None;
        if let Some(adapter) = adapter {
            MFCreateAttributes(&mut attributes, 1)?;
            let attributes = attributes
                .as_ref()
                .ok_or_else(|| Error::new(E_POINTER, "Missing encoder enumeration attributes"))?;
            // Media Foundation expects a blob in the Windows LUID layout.
            let mut luid_bytes = [0; 8];
            luid_bytes[..4].copy_from_slice(&adapter.LowPart.to_le_bytes());
            luid_bytes[4..].copy_from_slice(&adapter.HighPart.to_le_bytes());
            attributes.SetBlob(&MFT_ENUM_ADAPTER_LUID, &luid_bytes)?;
        }

        MFTEnum2(
            MFT_CATEGORY_VIDEO_ENCODER,
            MFT_ENUM_FLAG_HARDWARE,
            None,
            Some(&output_type),
            attributes.as_ref(),
            &mut activations,
            &mut count,
        )?;
        if count == 0 {
            CoTaskMemFree(Some(activations.cast()));
            return Ok(Vec::new());
        }
        if activations.is_null() {
            return Err(Error::new(
                E_POINTER,
                "MFTEnum2 returned no activation array",
            ));
        }

        // MFTEnum2 transfers ownership of each COM reference and the array.
        let entries = slice::from_raw_parts_mut(activations, count as usize);
        let result = entries.iter_mut().filter_map(Option::take).collect();
        CoTaskMemFree(Some(activations.cast()));
        Ok(result)
    }
}

fn encoder_name(activation: &IMFActivate) -> Result<String> {
    unsafe {
        let length = match activation.GetStringLength(&MFT_FRIENDLY_NAME_Attribute) {
            Ok(length) => length as usize,
            Err(error) if error.code() == MF_E_ATTRIBUTENOTFOUND => {
                return Ok(String::from("(name unavailable)"));
            }
            Err(error) => return Err(error),
        };
        let mut name = vec![0; length + 1];
        activation.GetString(&MFT_FRIENDLY_NAME_Attribute, &mut name, None)?;
        Ok(String::from_utf16_lossy(&name[..length]))
    }
}
