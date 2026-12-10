//! A page of the built PDF, or a region of it, as a PNG, so that an agent sees a figure without the screen. Each system
//! renders it its own way, in `sys`; what part of the page and at what size is decided here.

use std::path::PathBuf;
use std::sync::Arc;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::service::Service;
use crate::{CoreError, messages, sys};

/// The width a whole page is rendered at when no scale is asked for, in pixels.
const PAGE_WIDTH: f64 = 1200.0;
/// The most pixels an image has on its long side.
pub(crate) const LONGEST: f64 = 2000.0;
/// The most pixels to a point.
const MOST_SCALE: f64 = 8.0;

// A rectangle on a page, in points from its top-left corner.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct Region {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

#[derive(Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct RenderedPage {
    pub page: u32,
    #[schemars(extend("contentEncoding" = "base64"))]
    pub png: String,
    // The image's size in pixels.
    pub width: u32,
    pub height: u32,
    // The page's size in points.
    pub page_width: f64,
    pub page_height: f64,
    // The part of the page shown, cut to the page.
    pub region: Region,
    // Pixels to a point.
    pub scale: f64,
}

/// What part of a page to render, how large, and the image's size in pixels.
#[derive(Debug, PartialEq)]
pub(crate) struct Fit {
    pub region: Region,
    pub scale: f64,
    pub width: u32,
    pub height: u32,
}

/// What a renderer gives back: the PNG, the page’s size in points as shown, and how the image was fitted to it.
pub(crate) type Drawn = (Vec<u8>, (f64, f64), Fit);

/// The region asked for cut to the page, and the scale: the one asked for, else a page about 1200 pixels wide, at most
/// 2000 pixels on the long side either way.
pub(crate) fn fit(
    page: (f64, f64),
    region: Option<Region>,
    scale: Option<f64>,
) -> Result<Fit, CoreError> {
    let (page_width, page_height) = page;
    let asked = region.unwrap_or(Region {
        x: 0.0,
        y: 0.0,
        width: page_width,
        height: page_height,
    });
    let numbers = [asked.x, asked.y, asked.width, asked.height];
    let off = || CoreError::bad_request(messages::region_off_page(page_width, page_height));
    if numbers.iter().any(|n| !n.is_finite()) || asked.width <= 0.0 || asked.height <= 0.0 {
        return Err(off());
    }
    let (left, top) = (
        asked.x.clamp(0.0, page_width),
        asked.y.clamp(0.0, page_height),
    );
    let right = (asked.x + asked.width).clamp(0.0, page_width);
    let bottom = (asked.y + asked.height).clamp(0.0, page_height);
    if right - left < 1.0 || bottom - top < 1.0 {
        return Err(off());
    }
    let region = Region {
        x: left,
        y: top,
        width: right - left,
        height: bottom - top,
    };
    let scale = scale.filter(|scale| scale.is_finite() && *scale > 0.0);
    let scale = scale.unwrap_or(PAGE_WIDTH / page_width.max(1.0));
    let scale = scale
        .min(MOST_SCALE)
        .min(LONGEST / region.width.max(region.height));
    let pixels = |points: f64| ((points * scale).round() as u32).max(1);
    Ok(Fit {
        width: pixels(region.width),
        height: pixels(region.height),
        region,
        scale,
    })
}

/// Renders a page of the PDF off the session's thread.
pub(crate) async fn render(
    service: Arc<Service>,
    owner: u64,
    pdf: PathBuf,
    page: u32,
    region: Option<Region>,
    scale: Option<f64>,
) -> Result<RenderedPage, CoreError> {
    if page < 1 {
        return Err(CoreError::bad_request(messages::no_page(page)));
    }
    let path = service.tool_paths().0;
    let rendered = sys::render_page(&service.processes, owner, &path, &pdf, page, move |size| {
        fit(size, region, scale)
    })
    .await?;
    let (png, (page_width, page_height), fit) = rendered;
    Ok(RenderedPage {
        page,
        png: STANDARD.encode(png),
        width: fit.width,
        height: fit.height,
        page_width,
        page_height,
        region: fit.region,
        scale: fit.scale,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_page_is_about_1200_pixels_wide_and_a_region_is_cut_to_it_and_capped() {
        let letter = (612.0, 792.0);
        let whole = fit(letter, None, None).unwrap();
        assert_eq!((whole.width, whole.height), (1200, 1553));
        let corner = Region {
            x: -10.0,
            y: 700.0,
            width: 110.0,
            height: 200.0,
        };
        let cut = fit(letter, Some(corner), Some(2.0)).unwrap();
        let expected = Region {
            x: 0.0,
            y: 700.0,
            width: 100.0,
            height: 92.0,
        };
        assert_eq!((cut.region, cut.width, cut.height), (expected, 200, 184));
        let huge = fit(letter, None, Some(100.0)).unwrap();
        assert_eq!(huge.height, 2000);
        assert!(huge.width < 2000);
        let small = Region {
            x: 10.0,
            y: 10.0,
            width: 5.0,
            height: 5.0,
        };
        assert_eq!(fit(letter, Some(small), Some(100.0)).unwrap().width, 40);
        let away = Region { x: 700.0, ..small };
        assert!(fit(letter, Some(away), None).is_err());
        assert!(
            fit(
                letter,
                Some(Region {
                    width: f64::NAN,
                    ..small
                }),
                None
            )
            .is_err()
        );
    }
}
