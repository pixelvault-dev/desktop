//! PNG encoding + upload to the PixelVault API.
//!
//! - No key → the **keyless** (anonymous) path: temporary (~30-day) upload. The
//!   response carries a one-time delete token, used by `delete_anonymous`.
//! - With a key → a **keyed** upload; pass `expires_in` for an ephemeral one.
//! Response envelope: `{ "data": { "id": ..., "url": ..., "delete_token"?: ... } }`.

use std::io::Cursor;
use std::time::Duration;

use serde::Deserialize;

use crate::config::api_base;
use crate::state::DeleteHandle;

/// Upload failure. `Unauthorized` (401/403) is separated so the caller can clear
/// a revoked/expired key and prompt re-sign-in. Messages are user-safe (never
/// the raw response body).
pub enum UploadError {
    Unauthorized,
    Failed(String),
}

impl UploadError {
    pub fn message(&self) -> String {
        match self {
            UploadError::Unauthorized => "Your session has expired.".to_string(),
            UploadError::Failed(m) => m.clone(),
        }
    }
}

#[derive(Deserialize)]
struct UploadEnvelope {
    data: UploadData,
}

#[derive(Deserialize)]
struct UploadData {
    url: String,
    branded_url: Option<String>,
    #[serde(default)]
    id: Option<String>,
    /// Only on keyless uploads.
    #[serde(default)]
    delete_token: Option<String>,
}

/// A finished upload: the URL to paste and, for a keyless upload, what deletes it.
pub struct Uploaded {
    pub url: String,
    pub delete: Option<DeleteHandle>,
}

/// Encode raw RGBA8 bytes (as delivered by the clipboard) to a PNG byte vector.
pub fn encode_png(width: u32, height: u32, rgba: Vec<u8>) -> Result<Vec<u8>, String> {
    let img = image::RgbaImage::from_raw(width, height, rgba)
        .ok_or_else(|| "clipboard image buffer size mismatch".to_string())?;
    let mut out = Cursor::new(Vec::new());
    image::DynamicImage::ImageRgba8(img)
        .write_to(&mut out, image::ImageFormat::Png)
        .map_err(|e| format!("png encode failed: {e}"))?;
    Ok(out.into_inner())
}

/// Options for a keyed (signed-in) upload.
#[derive(Default)]
pub struct KeyedOptions {
    /// Ephemeral image TTL in seconds (when the image itself auto-archives).
    pub expires_in: Option<u64>,
    /// Upload privately (mint a signed URL). Requires a secret key.
    pub private: bool,
    /// Signed-URL lifetime in seconds when `private` (the pasted link's TTL).
    pub sign_expires_in: Option<u64>,
}

/// Upload a PNG and return the hosted URL (plus a delete handle when keyless).
///
/// - `api_key`: `Some` → keyed; `None` → anonymous temporary (always public).
/// - `opts`: keyed-only knobs (image TTL, private/signed URL). Ignored when
///   anonymous — the server ignores `visibility` without a secret key anyway.
///
/// For a private upload the returned URL is the **signed** URL, ready to paste.
pub fn upload_png(
    png: Vec<u8>,
    api_key: Option<&str>,
    opts: KeyedOptions,
) -> Result<Uploaded, UploadError> {
    let client = http_client()?;

    let part = reqwest::blocking::multipart::Part::bytes(png)
        .file_name("clipboard.png")
        .mime_str("image/png")
        .map_err(|e| UploadError::Failed(e.to_string()))?;
    let mut form = reqwest::blocking::multipart::Form::new().part("file", part);
    if api_key.is_some() {
        if let Some(secs) = opts.expires_in {
            form = form.text("expires_in", secs.to_string());
        }
        if opts.private {
            form = form.text("visibility", "private");
            if let Some(secs) = opts.sign_expires_in {
                form = form.text("sign_expires_in", secs.to_string());
            }
        }
    }

    let mut req = client.post(format!("{}/v1/images", api_base())).multipart(form);
    if let Some(key) = api_key {
        req = req.bearer_auth(key);
    }

    let resp = req.send().map_err(|e| UploadError::Failed(e.to_string()))?;
    let status = resp.status();
    if !status.is_success() {
        if status.as_u16() == 401 || status.as_u16() == 403 {
            return Err(UploadError::Unauthorized);
        }
        // Friendly, body-free messages for the common cases.
        let msg = match status.as_u16() {
            402 => {
                "Private image limit reached — upgrade for unlimited private images.".to_string()
            }
            413 => "Image is too large.".to_string(),
            429 => "Rate limit reached — try again shortly.".to_string(),
            s => format!("Upload failed ({s})."),
        };
        return Err(UploadError::Failed(msg));
    }

    let env: UploadEnvelope = resp
        .json()
        .map_err(|e| UploadError::Failed(format!("bad response: {e}")))?;
    let UploadData { url, branded_url, id, delete_token } = env.data;
    // Only keyless uploads are deleted with a token; keyed ones use the account.
    let delete = match (api_key, id, delete_token) {
        (None, Some(id), Some(token)) => DeleteHandle::new(id, token),
        _ => None,
    };
    Ok(Uploaded { url: branded_url.unwrap_or(url), delete })
}

/// Result of deleting a keyless upload with its delete token.
pub enum DeleteOutcome {
    Deleted,
    /// 404: already deleted or expired.
    AlreadyGone,
    /// 401: the API did not accept the token.
    Refused,
}

/// `DELETE /v1/images/{id}` authorized by the upload's own delete token (no API key).
pub fn delete_anonymous(handle: &DeleteHandle) -> Result<DeleteOutcome, String> {
    let resp = http_client()
        .map_err(|e| e.message())?
        .delete(format!("{}/v1/images/{}", api_base(), handle.id))
        .bearer_auth(&handle.token)
        .send()
        .map_err(|e| e.to_string())?;
    match resp.status().as_u16() {
        200..=299 => Ok(DeleteOutcome::Deleted),
        404 => Ok(DeleteOutcome::AlreadyGone),
        401 => Ok(DeleteOutcome::Refused),
        429 => Err("Rate limit reached — try again shortly.".to_string()),
        s => Err(format!("Delete failed ({s}).")),
    }
}

fn http_client() -> Result<reqwest::blocking::Client, UploadError> {
    reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(30))
        .build()
        .map_err(|e| UploadError::Failed(e.to_string()))
}
