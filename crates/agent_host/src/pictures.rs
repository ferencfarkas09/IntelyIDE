//! Pictures a tool returned (a screenshot, an image file it read): the sidecar sends their bytes next to the `tool.result`, this
//! module stores them and the event keeps references only. The store has the shape of the attachment store (a folder per run, the
//! seven-day sweep) but a directory of its own, [`DIR`]: `attachments/` is readable by the agent of every run, and a screenshot one
//! run took of your browser is nobody else's business.

use base64::engine::general_purpose::STANDARD;
use base64::Engine;
use intely_agent_core::events::types::{AttachmentRef, ImageBlob};
use intely_attachments::{Store, MAX_IMAGE_BYTES};

/// `<state dir>/pictures`. Not a context directory of any run: the jail refuses it to agents like the rest of the state directory.
pub const DIR: &str = "pictures";
/// Pictures kept of one tool result; a tool that returns more shows the first ones.
pub const MAX_PER_RESULT: usize = 12;

/// The folder of a run in the store. Run ids are UUIDs; anything else is refused by the store's own name check.
pub fn folder(agent_id: &str) -> String {
    format!("run-{agent_id}")
}

/// What the bytes really are. The tool's word is not taken for it: only these four are ever stored and shown.
fn sniff(b: &[u8]) -> Option<(&'static str, &'static str)> {
    if b.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some(("image/png", "png"))
    } else if b.starts_with(b"\xff\xd8\xff") {
        Some(("image/jpeg", "jpg"))
    } else if b.starts_with(b"GIF87a") || b.starts_with(b"GIF89a") {
        Some(("image/gif", "gif"))
    } else if b.len() > 12 && b.starts_with(b"RIFF") && &b[8..12] == b"WEBP" {
        Some(("image/webp", "webp"))
    } else {
        None
    }
}

/// Stores the pictures of one result, in order. A picture that cannot be stored is left out (its `[image]` stays in the output
/// text) and never fails the event: the log and the window must get the result whatever happens to its pictures.
pub fn store_all(store: &Store, agent_id: &str, blobs: &[ImageBlob]) -> Vec<AttachmentRef> {
    let folder = folder(agent_id);
    let keep = |b: &ImageBlob| store_one(store, &folder, b).map_err(|e| eprintln!("agent host: a picture of {agent_id} was not kept: {e}")).ok();
    blobs.iter().take(MAX_PER_RESULT).filter_map(keep).collect()
}

fn store_one(store: &Store, folder: &str, blob: &ImageBlob) -> Result<AttachmentRef, String> {
    // (checked before decoding: base64 is 4 characters for 3 bytes)
    if blob.data.len() as u64 / 4 * 3 > MAX_IMAGE_BYTES + 3 {
        return Err("larger than the limit".into());
    }
    let bytes = STANDARD.decode(blob.data.as_bytes()).map_err(|e| e.to_string())?;
    let (mime, ext) = sniff(&bytes).ok_or("not a PNG, JPEG, GIF or WebP")?;
    store.make_room(folder, bytes.len() as u64).map_err(|e| e.to_string())?;
    let meta = store.import_bytes(folder, &format!("picture.{ext}"), Some(mime), &bytes, None).map_err(|e| e.to_string())?.meta;
    let name = blob.name.as_deref().map(intely_attachments::sanitize_name).unwrap_or_else(|| meta.name.clone());
    Ok(AttachmentRef { id: meta.id, name, mime: mime.into(), size: bytes.len() as u32, kind: "image".into(), sha256: meta.sha256 })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn png(n: u8, len: usize) -> Vec<u8> {
        let mut b = b"\x89PNG\r\n\x1a\n".to_vec();
        b.resize(len.max(16), n);
        b
    }

    fn blob(bytes: &[u8], name: Option<&str>) -> ImageBlob {
        ImageBlob { mime: "image/png".into(), name: name.map(Into::into), data: STANDARD.encode(bytes) }
    }

    fn names(refs: &[AttachmentRef]) -> Vec<&str> {
        refs.iter().map(|r| r.name.as_str()).collect()
    }

    #[test]
    fn a_picture_is_stored_and_can_be_read_back_by_its_id_alone() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::new(dir.path());
        let bytes = png(1, 400);
        let refs = store_all(&store, "a-1", &[blob(&bytes, Some("/tmp/out/home screen.png")), blob(&png(2, 400), None)]);
        assert_eq!(names(&refs), ["home screen.png", "picture.png"]);
        assert_eq!((refs[0].mime.as_str(), refs[0].kind.as_str(), refs[0].size), ("image/png", "image", 400));
        // the transcript only knows the id
        let at = store.locate(&refs[0].id).unwrap();
        assert_eq!(at.draft_id, "run-a-1");
        assert_eq!(store.read(&at.draft_id, &at.id).unwrap(), bytes);
    }

    #[test]
    fn what_is_not_a_picture_is_left_out_and_the_others_stay() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::new(dir.path().join("store"));
        let svg = blob(b"<svg xmlns='http://www.w3.org/2000/svg'><script/></svg>", Some("x.png"));
        let broken = ImageBlob { mime: "image/png".into(), name: None, data: "not base64 !".into() };
        let big = blob(&png(3, MAX_IMAGE_BYTES as usize + 10), None);
        let refs = store_all(&store, "a-1", &[svg, broken, big, blob(&png(4, 64), Some("ok.png"))]);
        assert_eq!(names(&refs), ["ok.png"]);
        // a run id is one folder name, never a path
        assert!(store_all(&store, "x/../../a", &[blob(&png(5, 64), None)]).is_empty());
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1, "nothing was written outside the store");
    }

    #[test]
    fn a_result_with_many_pictures_shows_the_first_ones() {
        let dir = tempfile::tempdir().unwrap();
        let blobs: Vec<ImageBlob> = (0..20).map(|i| blob(&png(i, 64), None)).collect();
        assert_eq!(store_all(&Store::new(dir.path()), "a-1", &blobs).len(), MAX_PER_RESULT);
    }
}
