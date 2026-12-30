use std::{mem::size_of, ptr::from_mut};
use windows::Win32::Devices::Display::{
    DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME, DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_NAME,
    DISPLAYCONFIG_DEVICE_INFO_HEADER, DISPLAYCONFIG_MODE_INFO, DISPLAYCONFIG_PATH_INFO,
    DISPLAYCONFIG_SOURCE_DEVICE_NAME, DISPLAYCONFIG_TARGET_DEVICE_NAME, DisplayConfigGetDeviceInfo,
    GetDisplayConfigBufferSizes, QDC_ONLY_ACTIVE_PATHS, QueryDisplayConfig,
};
use windows::Win32::Foundation::{
    E_INVALIDARG, ERROR_INSUFFICIENT_BUFFER, ERROR_SUCCESS, WIN32_ERROR,
};
use windows::Win32::Graphics::Dxgi::DXGI_ERROR_NOT_FOUND;
use windows::core::{Error, Result};

pub struct Display {
    pub name: String,
    pub source_name: String,
    pub refresh_hz: Option<f64>,
}

pub fn find_display(name: &str) -> Result<Display> {
    let mut matching_display = None;
    let mut active_names = Vec::new();

    for path in active_paths()? {
        let mut target = DISPLAYCONFIG_TARGET_DEVICE_NAME {
            header: DISPLAYCONFIG_DEVICE_INFO_HEADER {
                r#type: DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_NAME,
                size: size_of::<DISPLAYCONFIG_TARGET_DEVICE_NAME>() as u32,
                adapterId: path.targetInfo.adapterId,
                id: path.targetInfo.id,
            },
            ..Default::default()
        };
        // The packet starts with the header and the call writes the full structure.
        let status = unsafe { DisplayConfigGetDeviceInfo(from_mut(&mut target).cast()) };
        WIN32_ERROR(status as u32).ok()?;

        let friendly_name = wide_name(&target.monitorFriendlyDeviceName);
        if !friendly_name.eq_ignore_ascii_case(name) {
            if !friendly_name.is_empty() {
                active_names.push(friendly_name);
            }
            continue;
        }
        if matching_display.is_some() {
            return Err(Error::new(
                E_INVALIDARG,
                format!("More than one active display is named '{name}'"),
            ));
        }

        let mut source = DISPLAYCONFIG_SOURCE_DEVICE_NAME {
            header: DISPLAYCONFIG_DEVICE_INFO_HEADER {
                r#type: DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME,
                size: size_of::<DISPLAYCONFIG_SOURCE_DEVICE_NAME>() as u32,
                adapterId: path.sourceInfo.adapterId,
                id: path.sourceInfo.id,
            },
            ..Default::default()
        };
        let status = unsafe { DisplayConfigGetDeviceInfo(from_mut(&mut source).cast()) };
        WIN32_ERROR(status as u32).ok()?;

        let refresh = path.targetInfo.refreshRate;
        matching_display = Some(Display {
            name: friendly_name,
            source_name: wide_name(&source.viewGdiDeviceName),
            refresh_hz: (refresh.Numerator != 0 && refresh.Denominator != 0)
                .then(|| f64::from(refresh.Numerator) / f64::from(refresh.Denominator)),
        });
    }

    matching_display.ok_or_else(|| {
        let active_names = if active_names.is_empty() {
            String::from("none reported")
        } else {
            active_names.join(", ")
        };
        Error::new(
            DXGI_ERROR_NOT_FOUND,
            format!("Active display '{name}' not found. Active display names: {active_names}"),
        )
    })
}

fn active_paths() -> Result<Vec<DISPLAYCONFIG_PATH_INFO>> {
    loop {
        let mut path_count = 0;
        let mut mode_count = 0;
        let status = unsafe {
            GetDisplayConfigBufferSizes(QDC_ONLY_ACTIVE_PATHS, &mut path_count, &mut mode_count)
        };
        status.ok()?;
        if path_count == 0 {
            return Ok(Vec::new());
        }

        let mut paths = vec![DISPLAYCONFIG_PATH_INFO::default(); path_count as usize];
        let mut modes = vec![DISPLAYCONFIG_MODE_INFO::default(); mode_count as usize];
        let status = unsafe {
            QueryDisplayConfig(
                QDC_ONLY_ACTIVE_PATHS,
                &mut path_count,
                paths.as_mut_ptr(),
                &mut mode_count,
                modes.as_mut_ptr(),
                None,
            )
        };
        // A display can be attached or removed between the two calls.
        match status {
            ERROR_INSUFFICIENT_BUFFER => continue,
            ERROR_SUCCESS => {
                paths.truncate(path_count as usize);
                return Ok(paths);
            }
            error => return Err(error.into()),
        }
    }
}

pub fn wide_name(units: &[u16]) -> String {
    let end = units
        .iter()
        .position(|&unit| unit == 0)
        .unwrap_or(units.len());
    String::from_utf16_lossy(&units[..end])
}
