//! `POST /api/v2/usage/you/card` and `POST /api/v2/usage/activity/card`:
//! a share card of exactly the summary a phone shows, posted back with the
//! design it wants, so a summary the phone added up from several computers
//! draws the same as one read here. The body is
//! `{"design": "...", "summary": {...}}`; every summary field defaults, and
//! a summary is bounded before it is drawn (see the summaries' `bounded`).
//! The PNG names the design it was drawn in, like `GET .../you/card`.

use super::{ApiError, Device, Shared};
use axum::{
    body::{Body, to_bytes},
    extract::State,
    http::{HeaderName, StatusCode, header},
    response::IntoResponse,
};
use serde::{Deserialize, de::DeserializeOwned};
use sheprd_traces::{
    habits::{self, card::Design},
    usage::summary,
};

/// The response header naming the design a card was drawn in. A computer
/// from before the designs sends none and draws Classic whatever was asked,
/// which is how the phones tell the two apart.
pub(super) const CARD_DESIGN_HEADER: &str = "x-sheprd-card-design";
/// The largest body a phone may post.
pub(super) const MAX_BODY: usize = 1024 * 1024;

#[derive(Debug, thiserror::Error)]
pub(crate) enum Error {
    #[error("the card's body is over 1 MiB")]
    TooLarge,
    #[error("the card's body is not a design and a summary: {0}")]
    Body(#[source] serde_json::Error),
    #[error("design must be classic, receipt, story, or grid")]
    Design,
    #[error(transparent)]
    Days(#[from] habits::TooManyDays),
    #[error(transparent)]
    Points(#[from] summary::TooManyPoints),
    #[error("drawing the card stopped")]
    Stopped,
    #[error(transparent)]
    Card(#[from] habits::card::Error),
}

impl Error {
    pub(super) fn status(&self) -> StatusCode {
        match self {
            Self::TooLarge | Self::Body(_) | Self::Design | Self::Days(_) | Self::Points(_) => {
                StatusCode::BAD_REQUEST
            }
            Self::Stopped | Self::Card(_) => StatusCode::INTERNAL_SERVER_ERROR,
        }
    }
}

/// What a phone posts: the design's name and the summary it shows.
#[derive(Debug, Deserialize)]
struct Posted<S> {
    design: Option<String>,
    #[serde(default)]
    summary: S,
}

/// The posted body, at most [`MAX_BODY`] bytes, as a design and a summary.
async fn posted<S: DeserializeOwned + Default>(body: Body) -> Result<Posted<S>, Error> {
    let bytes = to_bytes(body, MAX_BODY)
        .await
        .map_err(|_| Error::TooLarge)?;
    serde_json::from_slice(&bytes).map_err(Error::Body)
}

fn design(name: Option<&str>) -> Result<Design, Error> {
    match name {
        Some(name) => Design::parse(name).ok_or(Error::Design),
        None => Ok(Design::default()),
    }
}

/// A PNG card's headers, naming the design it was drawn in.
pub(super) fn headers(design: &'static str) -> [(HeaderName, &'static str); 3] {
    [
        (header::CONTENT_TYPE, "image/png"),
        (header::CACHE_CONTROL, "no-store"),
        (HeaderName::from_static(CARD_DESIGN_HEADER), design),
    ]
}

/// `POST /api/v2/usage/you/card`: the You card of the posted summary.
pub(super) async fn you(
    State(_state): State<Shared>,
    _device: Device,
    body: Body,
) -> Result<impl IntoResponse, ApiError> {
    let posted = posted::<habits::Summary>(body).await?;
    let design = design(posted.design.as_deref())?;
    let summary = posted.summary.bounded().map_err(Error::from)?;
    let png = tokio::task::spawn_blocking(move || habits::card::png(&summary, design))
        .await
        .map_err(|_| Error::Stopped)?
        .map_err(Error::from)?;
    Ok((headers(design.as_str()), png))
}

/// `POST /api/v2/usage/activity/card`: the cost card of the posted usage
/// summary.
pub(super) async fn cost(
    State(_state): State<Shared>,
    _device: Device,
    body: Body,
) -> Result<impl IntoResponse, ApiError> {
    let posted = posted::<summary::Summary>(body).await?;
    let design = design(posted.design.as_deref())?;
    let summary = posted.summary.bounded().map_err(Error::from)?;
    let png =
        tokio::task::spawn_blocking(move || sheprd_traces::usage::card::png(&summary, design))
            .await
            .map_err(|_| Error::Stopped)?
            .map_err(Error::from)?;
    Ok((headers(design.as_str()), png))
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    #[test]
    fn cards_name_the_design_they_were_drawn_in() {
        for name in Design::ALL.map(Design::as_str) {
            let named = headers(name)
                .iter()
                .find(|(header, _)| header == CARD_DESIGN_HEADER)
                .map(|(_, value)| *value);
            assert_eq!(named, Some(name));
        }
    }

    #[test]
    fn designs_default_and_refuse_unknown_names() {
        assert_eq!(design(None).unwrap(), Design::Classic);
        for expected in Design::ALL {
            assert_eq!(design(Some(expected.as_str())).unwrap(), expected);
        }
        assert!(matches!(design(Some("poster")), Err(Error::Design)));
    }
}
