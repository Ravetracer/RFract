// SPDX-License-Identifier: LGPL-3.0-or-later

//! Intel Open Image Denoise through `rtc_common::oidn` (loaded at run time). Besides the
//! standard places the library is searched in `RFR_OIDN_DIR` and in `oidn/` of the source
//! tree (filled by `tools/fetch_oidn.py`).

use std::path::PathBuf;

pub use rtc_common::oidn::DeviceType;

/// Environment variable with a folder that contains the OIDN library.
pub const DIR_ENV: &str = "RFR_OIDN_DIR";

fn configure() {
    rtc_common::oidn::configure(DIR_ENV, concat!(env!("CARGO_MANIFEST_DIR"), "/../../oidn"));
}

/// Path of the OIDN library, or why it is not available.
pub fn library() -> Result<PathBuf, String> {
    configure();
    rtc_common::oidn::library()
}

/// Denoises `color` (RGB, `width` × `height`, top to bottom) in place, see
/// `rtc_common::oidn::Oidn::denoise`. Returns the device type used.
#[allow(clippy::too_many_arguments)]
pub fn denoise(
    color: &mut [f32],
    width: usize,
    height: usize,
    hdr: bool,
    srgb: bool,
    prefer: DeviceType,
    albedo: Option<&[f32]>,
    normal: Option<&[f32]>,
) -> Result<DeviceType, String> {
    configure();
    rtc_common::oidn::denoise(color, width, height, hdr, srgb, prefer, albedo, normal, rtc_common::oidn::QUALITY_DEFAULT)
}
