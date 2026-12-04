//! People's photos in their avatars' place (issue #223): the person's photo as the session knows
//! it (their contact's, or their organisation's), cropped to the circle; their initials while
//! there's none. Who was shown is noted, for the session to ask after their photos as the frame
//! ends ([`take_shown`]). The mail list's rows ([`list_avatar`]) may also show the sender's
//! domain's website icon while there's no photo (a fork patch, declined upstream), noted for the
//! session to ask after ([`take_icon_senders`]).

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use egui::{Color32, Pos2, Rect, Ui, pos2, vec2};
use mailcraft_engine::Session;

use super::widgets;

/// The most photos kept as pictures for drawing, and people noted in a frame.
const MAX_TEXTURES: usize = 300;
const MAX_SHOWN: usize = 200;
/// The size photos are decoded at (they're drawn at most 72 points across).
const DECODED: u32 = 160;
/// The size domain icons are decoded at (drawn 16 points across; a larger one shrunk, a
/// smaller one never enlarged), and the most kept.
const FAVICON_DECODED: u32 = 32;
const MAX_FAVICONS: usize = 300;

/// The photos drawn, as pictures, by address: the photo each was made from (to tell when it
/// changes), and the picture (`None`: it couldn't be read).
#[derive(Default)]
struct Kept {
    textures: HashMap<String, (Arc<[u8]>, Option<egui::TextureHandle>)>,
    /// The domains' icons drawn, by domain (`None`: it couldn't be read, not tried again
    /// every frame).
    favicons: HashMap<String, Option<egui::TextureHandle>>,
    shown: Vec<String>,
    /// The senders whose row showed no photo: the session asks after their domains' icons
    /// ([`take_icon_senders`]).
    icon_senders: Vec<String>,
}

type Shared = Arc<Mutex<Kept>>;

fn kept(ctx: &egui::Context) -> Shared {
    ctx.data_mut(|d| d.get_temp_mut_or_default::<Shared>(egui::Id::unique("people-photos")).clone())
}

/// A person's avatar: their photo where there's one, else `initials` on `color`.
pub fn avatar(ui: &Ui, s: &Session, center: Pos2, radius: f32, email: &str, initials: &str, color: Color32) {
    let photo = (!email.trim().is_empty()).then(|| s.photo(email)).flatten();
    let shared = kept(ui.ctx());
    let texture = {
        let Ok(mut k) = shared.lock() else {
            return widgets::avatar(ui, center, radius, initials, color);
        };
        if k.shown.len() < MAX_SHOWN && !email.trim().is_empty() && !k.shown.iter().any(|e| e.eq_ignore_ascii_case(email)) {
            k.shown.push(email.trim().to_string());
        }
        photo.as_ref().and_then(|photo| photo_texture(&mut k, ui, email, photo))
    };
    match texture {
        Some(tex) => round(ui, &tex, center, radius),
        None => widgets::avatar(ui, center, radius, initials, color),
    }
}

/// A mail list row's avatar: the person's photo where there's one, else — with the sender icons
/// setting on — their domain's website icon, else `initials` on `color`. Only the mail list
/// shows domain icons (a fork patch, declined upstream, and only here): asking a sender's own
/// web server for it tells that server who receives their mail, so the user turns it on
/// themselves, and `in_junk` (the mail arrived in Junk) is never noted. No photo: the sender is
/// noted, and the session asks after their domain's icon.
pub fn list_avatar(ui: &Ui, s: &Session, center: Pos2, radius: f32, email: &str, initials: &str, color: Color32, in_junk: bool) {
    let photo = (!email.trim().is_empty()).then(|| s.photo(email)).flatten();
    let shared = kept(ui.ctx());
    let texture = {
        let Ok(mut k) = shared.lock() else {
            return widgets::avatar(ui, center, radius, initials, color);
        };
        if k.shown.len() < MAX_SHOWN && !email.trim().is_empty() && !k.shown.iter().any(|e| e.eq_ignore_ascii_case(email)) {
            k.shown.push(email.trim().to_string());
        }
        match photo {
            Some(photo) => photo_texture(&mut k, ui, email, &photo),
            None => {
                if !in_junk
                    && s.prefs.sender_icons
                    && k.icon_senders.len() < MAX_SHOWN
                    && !k.icon_senders.iter().any(|e| e.eq_ignore_ascii_case(email))
                {
                    k.icon_senders.push(email.trim().to_string());
                }
                s.icon(email).and_then(|icon| favicon_texture(&mut k, ui, email, &icon))
            }
        }
    };
    match texture {
        Some(tex) => round(ui, &tex, center, radius),
        None => widgets::avatar(ui, center, radius, initials, color),
    }
}

/// A photo as a picture, made once for the bytes it's made from.
fn photo_texture(k: &mut Kept, ui: &Ui, email: &str, photo: &Arc<[u8]>) -> Option<egui::TextureHandle> {
    let key = email.trim().to_lowercase();
    let fresh = k.textures.get(&key).is_some_and(|(made_of, _)| Arc::ptr_eq(made_of, photo));
    if !fresh {
        if k.textures.len() >= MAX_TEXTURES {
            k.textures.clear();
        }
        let limit = ui.ctx().input(|i| i.max_texture_side).try_into().unwrap_or(u32::MAX);
        let tex = crate::reading::decode_pixels(&photo[..], DECODED, limit).map(|(image, filter)| {
            ui.ctx().load_texture(format!("photo:{key}"), image, egui::TextureOptions { magnification: egui::TextureFilter::Linear, ..filter })
        });
        k.textures.insert(key.clone(), (photo.clone(), tex));
    }
    k.textures.get(&key).and_then(|(_, t)| t.clone())
}

/// A domain's icon as a picture, made once per domain.
fn favicon_texture(k: &mut Kept, ui: &Ui, email: &str, icon: &Arc<[u8]>) -> Option<egui::TextureHandle> {
    let domain = mailcraft_engine::domain_of(email)?;
    if !k.favicons.contains_key(&domain) {
        if k.favicons.len() >= MAX_FAVICONS {
            k.favicons.clear();
        }
        let limit = ui.ctx().input(|i| i.max_texture_side).try_into().unwrap_or(u32::MAX);
        let tex = crate::reading::decode_pixels(&icon[..], FAVICON_DECODED, limit).map(|(image, filter)| {
            ui.ctx().load_texture(format!("favicon:{domain}"), image, egui::TextureOptions { magnification: egui::TextureFilter::Linear, ..filter })
        });
        k.favicons.insert(domain.clone(), tex);
    }
    k.favicons.get(&domain).cloned().flatten()
}

/// A photo in a circle: the middle of one that isn't square, as much as fills it.
pub fn round(ui: &Ui, tex: &egui::TextureHandle, center: Pos2, radius: f32) {
    let rect = Rect::from_center_size(center, vec2(radius * 2.0, radius * 2.0));
    let [w, h] = tex.size().map(|v| v.max(1) as f32);
    let uv = if w > h {
        let cut = (1.0 - h / w) / 2.0;
        Rect::from_min_max(pos2(cut, 0.0), pos2(1.0 - cut, 1.0))
    } else {
        let cut = (1.0 - w / h) / 2.0;
        Rect::from_min_max(pos2(0.0, cut), pos2(1.0, 1.0 - cut))
    };
    egui::Image::new((tex.id(), rect.size())).uv(uv).corner_radius(radius).paint_at(ui, rect);
}

/// A photo as a picture to draw, made once for the bytes it's given (`name`: one of its own for
/// each place that draws one); `None` when it can't be read.
pub fn texture_of(ui: &Ui, name: &str, photo: &Arc<[u8]>) -> Option<egui::TextureHandle> {
    type One = Arc<Mutex<Option<(Arc<[u8]>, Option<egui::TextureHandle>)>>>;
    let one = ui.ctx().data_mut(|d| d.get_temp_mut_or_default::<One>(egui::Id::unique("photo-texture").with(name)).clone());
    let mut k = one.lock().ok()?;
    if !k.as_ref().is_some_and(|(made_of, _)| Arc::ptr_eq(made_of, photo)) {
        let limit = ui.ctx().input(|i| i.max_texture_side).try_into().unwrap_or(u32::MAX);
        let tex = crate::reading::decode_pixels(photo, DECODED, limit).map(|(image, filter)| {
            ui.ctx().load_texture(format!("photo:{name}"), image, egui::TextureOptions { magnification: egui::TextureFilter::Linear, ..filter })
        });
        *k = Some((photo.clone(), tex));
    }
    k.as_ref().and_then(|(_, t)| t.clone())
}

/// Who was shown since this was last asked: the session asks after their photos.
pub fn take_shown(ctx: &egui::Context) -> Vec<String> {
    kept(ctx).lock().map(|mut k| std::mem::take(&mut k.shown)).unwrap_or_default()
}

/// Which senders the mail list drew with no photo since this was last asked: the session asks
/// after their domains' icons (only its own, and only with the setting on — see the engine's
/// `session::icons`).
pub fn take_icon_senders(ctx: &egui::Context) -> Vec<String> {
    kept(ctx).lock().map(|mut k| std::mem::take(&mut k.icon_senders)).unwrap_or_default()
}
