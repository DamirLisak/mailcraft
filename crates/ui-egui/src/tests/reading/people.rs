//! UI tests: the people above a message, by the contacts they're saved as.

use mailcraft_engine::model::EmailAddress;
use mailcraft_engine::model::pim::StoredCard;
use mailcraft_engine::model::vcard::{Card, Typed};

use super::*;

/// Save `n` people, `Person {i}` at `person{i}@example.org`, in the sample's address book.
fn save_people(a: &mut MailApp, n: usize) {
    let p = a.session.pim_mut("sample");
    let book = p.books.first().map(|b| b.id.clone()).unwrap_or_default();
    for i in 0..n {
        let card = Card {
            uid: format!("c{i}"),
            name: format!("Person {i}"),
            org: "Studio".into(),
            emails: vec![Typed { value: format!("person{i}@example.org"), ..Default::default() }],
            ..Default::default()
        };
        p.cards.push(StoredCard { book: book.clone(), card, ..Default::default() });
    }
}

/// A message from `from` to `to`, first in the Inbox, and opened.
fn open_message(a: &mut MailApp, from: &EmailAddress, to: Vec<EmailAddress>) {
    let d = mailcraft_engine::mime::Draft { subject: "Plans".into(), body: "See you there.".into(), to, ..Default::default() };
    let raw = mailcraft_engine::mime::build(&d, from, NOW, "<people@x>").unwrap();
    let key = with_raw(a, 9950, &raw);
    a.run("list.open", json!({"key": key.to_id()}));
}

/// What the frame shows, as a screen reader is told it: the named nodes on screen.
fn shown(ctx: &egui::Context, a: &mut MailApp, events: Vec<Event>) -> Vec<Named> {
    let nodes = named_in(&sized_frame(ctx, a, egui::vec2(1280.0, 800.0), events));
    nodes.into_iter().filter(|n| n.rect.is_some() && n.name().is_some()).collect()
}

/// A click with `button` on `at`, and what the frame after it shows.
fn click_with(ctx: &egui::Context, a: &mut MailApp, at: egui::Pos2, button: egui::PointerButton) -> Vec<Named> {
    click_at(ctx, a, at, button, Modifiers::NONE);
    shown(ctx, a, vec![])
}

/// Whether one of `nodes` is named `name`.
fn says(nodes: &[Named], name: &str) -> bool {
    nodes.iter().any(|n| n.name() == Some(name))
}

/// Someone saved as a contact gets "Edit contact…" and their card shows their saved name; someone
/// who isn't gets "Add to contacts…" (and the From line's button for it).
#[test]
fn people_above_a_message_are_found_among_the_contacts() {
    let (mut a, _) = app("people-known");
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    save_people(&mut a, 3);
    open_message(&mut a, &EmailAddress::new("Pat", "Person1@Example.org"), vec![EmailAddress::new("Quinn", "quinn@example.org")]);
    for _ in 0..2 {
        shown(&ctx, &mut a, vec![]);
    }
    let nodes = shown(&ctx, &mut a, vec![]);
    assert!(!says(&nodes, "Add to contacts"), "Pat is saved: {nodes:?}");
    let at = |nodes: &[Named], who: &str| nodes.iter().find(|n| n.name() == Some(who)).and_then(Named::centre).expect(who);
    // Right-clicked: what can be done with each.
    let pat = at(&nodes, "Pat");
    let menu = click_with(&ctx, &mut a, pat, egui::PointerButton::Secondary);
    assert!(says(&menu, "Edit contact…") && !says(&menu, "Add to contacts…"), "{menu:?}");
    shown(&ctx, &mut a, vec![key(Key::Escape, Modifiers::NONE)]);
    let nodes = shown(&ctx, &mut a, vec![]);
    let quinn = at(&nodes, "Quinn");
    let menu = click_with(&ctx, &mut a, quinn, egui::PointerButton::Secondary);
    assert!(says(&menu, "Add to contacts…") && !says(&menu, "Edit contact…"), "{menu:?}");
    shown(&ctx, &mut a, vec![key(Key::Escape, Modifiers::NONE)]);
    // Clicked: the card, with the name Pat is saved as.
    let nodes = shown(&ctx, &mut a, vec![]);
    let card = click_with(&ctx, &mut a, at(&nodes, "Pat"), egui::PointerButton::Primary);
    assert!(says(&card, "Person 1"), "{card:?}");
    assert!(says(&card, "Edit contact…"), "{card:?}");
}

/// A frame of a message to 50 people (the most named above it, about half of them saved), with no
/// contacts and with 5,000, and a fingerprint of what it draws (the same before and after a
/// change that only makes it faster). Run in release under the machine's lock:
/// `cargo test --release -p mailcraft-ui-egui --lib measure_people_above_a_message -- --ignored --nocapture`.
#[test]
#[ignore = "a measurement: run in release"]
fn measure_people_above_a_message() {
    use std::hash::{Hash, Hasher};
    let (mut a, _) = app("measure-people");
    let ctx = egui::Context::default();
    let to: Vec<EmailAddress> = (0..50).map(|i| EmailAddress::new(format!("Reader {i}"), format!("person{}@example.org", i * 197))).collect();
    open_message(&mut a, &EmailAddress::new("Pat", "pat@example.org"), to);
    let timed = |a: &mut MailApp, label: &str| {
        let texts = drawn_text(&ctx, a, egui::vec2(1280.0, 800.0));
        let mut h = std::collections::hash_map::DefaultHasher::new();
        for d in &texts {
            (&d.text, d.rect.min.x.to_bits(), d.rect.min.y.to_bits()).hash(&mut h);
        }
        let t = std::time::Instant::now();
        for _ in 0..100 {
            frame(&ctx, a, vec![]);
        }
        let each = t.elapsed().as_secs_f64() * 1000.0 / 100.0;
        println!("MEASURE a message to 50 people, {label}: {each:.3} ms a frame; drawn {} texts, {:016x}", texts.len(), h.finish());
        each
    };
    for _ in 0..3 {
        frame(&ctx, &mut a, vec![]);
    }
    let none = timed(&mut a, "no contacts");
    save_people(&mut a, 5000);
    let many = timed(&mut a, "5000 contacts");
    println!("MEASURE the contacts' part of a frame: {:.3} ms", many - none);
}

/// Issue #223: a sender whose contact has a photo shows it, in the list and above the message,
/// where their initials were; a picture that can't be read leaves the initials.
#[test]
fn a_contacts_photo_takes_the_place_of_their_initials() {
    let (mut a, _) = app("people-photos");
    let ctx = egui::Context::default();
    // A small picture, as a contact's card has it.
    let mut png = Vec::new();
    image::RgbaImage::from_pixel(8, 6, image::Rgba([200, 40, 40, 255]))
        .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
        .unwrap();
    let b64 = mailcraft_engine::model::base64::encode(&png);
    let p = a.session.pim_mut("sample");
    let book = p.books.first().map(|b| b.id.clone()).unwrap_or_default();
    for (uid, email, photo) in [("zoe", "zoe@studio.example", b64.as_str()), ("sam", "sam@studio.example", "bm90IGEgcGljdHVyZQ==")] {
        let card = Card {
            uid: uid.into(),
            name: uid.into(),
            emails: vec![Typed { value: email.into(), ..Default::default() }],
            extra: vec![format!("PHOTO;ENCODING=b;TYPE=PNG:{photo}")],
            ..Default::default()
        };
        p.cards.push(StoredCard { book: book.clone(), card, ..Default::default() });
    }
    a.session.pim_revision += 1;
    let named = |ctx: &egui::Context| -> Vec<String> {
        ctx.tex_manager().read().allocated().map(|(_, m)| m.name.clone()).filter(|n| n.starts_with("photo:")).collect()
    };
    for _ in 0..3 {
        frame(&ctx, &mut a, vec![]);
    }
    assert_eq!(named(&ctx), ["photo:zoe@studio.example"], "Zoe's drawn; Sam's isn't a picture");
    assert_eq!(a.session.photo("zoe@studio.example").as_deref(), Some(&png[..]));
    // Opened: above the message too, the same picture.
    let zoe = a.session.list.iter().find(|m| m.from.email == "zoe@studio.example").map(|m| m.key.clone()).expect("mail from Zoe");
    a.run("list.open", json!({"key": zoe.to_id()}));
    for _ in 0..3 {
        frame(&ctx, &mut a, vec![]);
    }
    assert_eq!(named(&ctx), ["photo:zoe@studio.example"]);
}

/// Senders' website icons in the mail list (a fork patch, declined upstream): with the setting
/// on, the sender's own favicon draws where their initials were; with it off, nothing is asked
/// for or drawn, and turning it off puts the initials back; mail in Junk is never noted for it.
/// MailCraft asks each sender's own web server for its icon, which tells that server who
/// receives their mail — so the setting starts off and this is the user's own choice.
#[test]
fn a_senders_website_icon_takes_the_place_of_their_initials() {
    /// The web asks the frame's end made, as the network layer would have them.
    struct RecordsAsks(std::sync::Arc<std::sync::Mutex<Vec<String>>>);
    impl crate::Backend for RecordsAsks {
        fn submit(&mut self, job: mailcraft_engine::model::Job) {
            if let mailcraft_engine::model::Job::FetchIcon { url, .. } = job {
                self.0.lock().unwrap().push(url);
            }
        }
        fn poll(&mut self) -> Vec<MailEvent> {
            vec![]
        }
    }
    let asks: std::sync::Arc<std::sync::Mutex<Vec<String>>> = Default::default();
    let store_dir = scratch("people-icons");
    let store = scratch_store(Store::open(&store_dir).unwrap());
    sample::seed_if_empty(&store, NOW).unwrap();
    let s = Session::open(Some(store), Clock::new(NOW, 0));
    let mut a = MailApp::new(s, Box::new(RecordsAsks(asks.clone())), Box::new(NullServices(NOW)));
    let ctx = egui::Context::default();
    // A small icon, such as a web server sends at its favicon address.
    let mut png = Vec::new();
    image::RgbaImage::from_pixel(16, 16, image::Rgba([40, 120, 200, 255]))
        .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
        .unwrap();
    // A true Windows .ico, as most web servers send there (the `image` crate reads one only
    // with its `ico` feature, crates/ui-egui/Cargo.toml).
    let mut ico = Vec::new();
    let png_frame = image::codecs::ico::IcoFrame::as_png(&[40, 120, 200, 255].repeat(16 * 16), 16, 16, image::ExtendedColorType::Rgba8).unwrap();
    image::codecs::ico::IcoEncoder::new(&mut std::io::Cursor::new(&mut ico)).encode_images(&[png_frame]).unwrap();
    assert_ne!(ico[..4], png[..4], "a real .ico isn't a renamed PNG");
    let drawn_icons = |ctx: &egui::Context| {
        ctx.tex_manager().read().allocated().map(|(_, m)| m.name.clone()).filter(|n| n.starts_with("favicon:")).collect::<Vec<String>>()
    };
    for _ in 0..3 {
        frame(&ctx, &mut a, vec![]);
    }
    // Off at first: no ask went out, no icon drawn.
    assert!(asks.lock().unwrap().is_empty(), "{:?}", asks.lock().unwrap());
    assert!(drawn_icons(&ctx).is_empty());

    // On: the list's senders' domains asked of their own servers, one ask per domain, not per
    // sender (the sample Inbox's senders all share theirs).
    a.run("view.senderIcons", json!({"on": true}));
    for _ in 0..2 {
        frame(&ctx, &mut a, vec![]);
    }
    let made = asks.lock().unwrap();
    let asked = made.iter().filter(|u| u.contains("studio.example")).count();
    drop(made);
    assert_eq!(asked, 1, "{:?}", asks.lock().unwrap());
    assert!(drawn_icons(&ctx).is_empty(), "nothing to draw until the server answers");

    // The server's answer: the icon draws where the initials were, asked with the .ico a real
    // server sends.
    a.session.apply(MailEvent::IconFetched {
        id: 0,
        url: "https://studio.example/favicon.ico".into(),
        final_url: "https://studio.example/favicon.ico".into(),
        data: Some(ico),
        error: None,
    });
    for _ in 0..2 {
        frame(&ctx, &mut a, vec![]);
    }
    assert_eq!(drawn_icons(&ctx), ["favicon:studio.example"]);

    // Mail in Junk: its senders are never noted for an ask.
    a.run("folder.open", json!({"account": "sample", "folder": "Junk"}));
    for _ in 0..2 {
        frame(&ctx, &mut a, vec![]);
    }
    assert!(!asks.lock().unwrap().iter().any(|u| u.contains("prizes.example")), "{:?}", asks.lock().unwrap());

    // Off again: the initials circle everywhere at once, and no more asks.
    a.run("view.senderIcons", json!({"on": false}));
    for _ in 0..2 {
        frame(&ctx, &mut a, vec![]);
    }
    assert!(a.session.icon("zoe@studio.example").is_none());
    assert!(!a.session.take_jobs().iter().any(|j| matches!(j, mailcraft_engine::model::Job::FetchIcon { .. })), "no more asks");
}

/// An SVG icon (what a page's `<link rel=icon>` most often names) draws where the sender's
/// initials were, read by its own renderer (`resvg`), where `image` reads nothing.
#[test]
fn an_svg_website_icon_draws_too() {
    let store_dir = scratch("people-icons-svg");
    let store = scratch_store(Store::open(&store_dir).unwrap());
    sample::seed_if_empty(&store, NOW).unwrap();
    struct Records(std::sync::Arc<std::sync::Mutex<Vec<String>>>);
    impl crate::Backend for Records {
        fn submit(&mut self, job: mailcraft_engine::model::Job) {
            if let mailcraft_engine::model::Job::FetchIcon { url, .. } = job {
                self.0.lock().unwrap().push(url);
            }
        }
        fn poll(&mut self) -> Vec<MailEvent> {
            vec![]
        }
    }
    let asks: std::sync::Arc<std::sync::Mutex<Vec<String>>> = Default::default();
    let mut a = MailApp::new(Session::open(Some(store), Clock::new(NOW, 0)), Box::new(Records(asks.clone())), Box::new(NullServices(NOW)));
    let ctx = egui::Context::default();
    // A leaf of a website's own, the way a page names it: a drawing, not a photo's pixels.
    let svg = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 8 8"><rect width="8" height="8" fill="#0a5"/></svg>"##.to_vec();
    a.run("view.senderIcons", json!({"on": true}));
    for _ in 0..2 {
        frame(&ctx, &mut a, vec![]);
    }
    let _ = a.session.take_jobs(); // the .ico ask went out; the answer is the SVG
    a.session.apply(MailEvent::IconFetched {
        id: 0,
        url: "https://studio.example/favicon.ico".into(),
        final_url: "https://studio.example/favicon.ico".into(),
        data: Some(svg),
        error: None,
    });
    for _ in 0..2 {
        frame(&ctx, &mut a, vec![]);
    }
    let drawn = ctx.tex_manager().read().allocated().map(|(_, m)| m.name.clone()).filter(|n| n.starts_with("favicon:")).collect::<Vec<String>>();
    assert_eq!(drawn, ["favicon:studio.example"], "{drawn:?}");
}

/// An icon's texture is made for the bytes it's made from: the session may hand different
/// bytes for the same domain (a fresh ask after the setting was off), and the texture is then
/// made again — its size says which one drew. Bytes that pass the engine's picture check but
/// read as nothing (`image` can't) leave no texture, and new bytes after them draw.
#[test]
fn an_icons_new_bytes_redraw_the_texture() {
    let store_dir = scratch("people-icons-redraw");
    let store = scratch_store(Store::open(&store_dir).unwrap());
    sample::seed_if_empty(&store, NOW).unwrap();
    struct Records(std::sync::Arc<std::sync::Mutex<Vec<String>>>);
    impl crate::Backend for Records {
        fn submit(&mut self, job: mailcraft_engine::model::Job) {
            if let mailcraft_engine::model::Job::FetchIcon { url, .. } = job {
                self.0.lock().unwrap().push(url);
            }
        }
        fn poll(&mut self) -> Vec<MailEvent> {
            vec![]
        }
    }
    let asks: std::sync::Arc<std::sync::Mutex<Vec<String>>> = Default::default();
    let mut a = MailApp::new(Session::open(Some(store), Clock::new(NOW, 0)), Box::new(Records(asks.clone())), Box::new(NullServices(NOW)));
    let ctx = egui::Context::default();
    let png = |side: u32, shade: [u8; 4]| {
        let mut bytes = Vec::new();
        image::RgbaImage::from_pixel(side, side, image::Rgba(shade))
            .write_to(&mut std::io::Cursor::new(&mut bytes), image::ImageFormat::Png)
            .unwrap();
        bytes
    };
    let drawn = |ctx: &egui::Context| {
        ctx.tex_manager()
            .read()
            .allocated()
            .map(|(_, m)| (m.name.clone(), m.size))
            .filter(|(n, _)| n.starts_with("favicon:"))
            .collect::<Vec<(String, [usize; 2])>>()
    };
    let answer = |a: &mut MailApp, ctx: &egui::Context, data: Vec<u8>| {
        a.session.apply(MailEvent::IconFetched {
            id: 0,
            url: "https://studio.example/favicon.ico".into(),
            final_url: "https://studio.example/favicon.ico".into(),
            data: Some(data),
            error: None,
        });
        for _ in 0..2 {
            frame(ctx, a, vec![]);
        }
    };
    // Bytes that pass the engine's picture check (a PNG's opening) but read as nothing: no
    // texture, and none for the run's rest of this ask.
    a.run("view.senderIcons", json!({"on": true}));
    for _ in 0..2 {
        frame(&ctx, &mut a, vec![]);
    }
    answer(&mut a, &ctx, [b'P', b'N', b'G', 0, b'j', b'u', b'n', b'k'].to_vec());
    assert!(drawn(&ctx).is_empty(), "{:?}", drawn(&ctx));
    // The setting off and on: a fresh ask, new bytes, and the texture drawn where none was.
    a.run("view.senderIcons", json!({"on": false}));
    a.run("view.senderIcons", json!({"on": true}));
    for _ in 0..2 {
        frame(&ctx, &mut a, vec![]);
    }
    answer(&mut a, &ctx, png(16, [200, 40, 40, 255]));
    assert_eq!(drawn(&ctx), [("favicon:studio.example".to_string(), [16, 16])], "{:?}", drawn(&ctx));
    // New bytes again: made again, the new one in the row, not the first one kept.
    a.run("view.senderIcons", json!({"on": false}));
    a.run("view.senderIcons", json!({"on": true}));
    for _ in 0..2 {
        frame(&ctx, &mut a, vec![]);
    }
    answer(&mut a, &ctx, png(20, [40, 120, 200, 255]));
    assert_eq!(drawn(&ctx), [("favicon:studio.example".to_string(), [20, 20])], "{:?}", drawn(&ctx));
}

/// An SVG that can't be read — no size, or none a renderer accepts — leaves no texture and no
/// panic; the drawing falls back to the initials of itself.
#[test]
fn a_malformed_svg_website_icon_draws_nothing() {
    let store_dir = scratch("people-icons-svg-bad");
    let store = scratch_store(Store::open(&store_dir).unwrap());
    sample::seed_if_empty(&store, NOW).unwrap();
    struct Records(std::sync::Arc<std::sync::Mutex<Vec<String>>>);
    impl crate::Backend for Records {
        fn submit(&mut self, job: mailcraft_engine::model::Job) {
            if let mailcraft_engine::model::Job::FetchIcon { url, .. } = job {
                self.0.lock().unwrap().push(url);
            }
        }
        fn poll(&mut self) -> Vec<MailEvent> {
            vec![]
        }
    }
    let asks: std::sync::Arc<std::sync::Mutex<Vec<String>>> = Default::default();
    let mut a = MailApp::new(Session::open(Some(store), Clock::new(NOW, 0)), Box::new(Records(asks.clone())), Box::new(NullServices(NOW)));
    let ctx = egui::Context::default();
    a.run("view.senderIcons", json!({"on": true}));
    for _ in 0..2 {
        frame(&ctx, &mut a, vec![]);
    }
    let _ = a.session.take_jobs();
    let drawn = |ctx: &egui::Context| {
        ctx.tex_manager()
            .read()
            .allocated()
            .map(|(_, m)| (m.name.clone(), m.size))
            .filter(|(n, _)| n.starts_with("favicon:"))
            .map(|(_, s)| s)
            .collect::<Vec<[usize; 2]>>()
    };
    let answer = |a: &mut MailApp, ctx: &egui::Context, data: &[u8]| {
        a.session.apply(MailEvent::IconFetched {
            id: 0,
            url: "https://studio.example/favicon.ico".into(),
            final_url: "https://studio.example/favicon.ico".into(),
            data: Some(data.to_vec()),
            error: None,
        });
        for _ in 0..2 {
            frame(ctx, a, vec![]);
        }
    };
    // An SVG whose tags don't close: read as nothing, no texture made of it.
    answer(&mut a, &ctx, b"<svg xmlns=\"http://www.w3.org/2000/svg\"><rect width=\"8\" height=\"8\"");
    assert!(drawn(&ctx).is_empty(), "{:?}", drawn(&ctx));
    // A zero square: the renderer's own default square stands in for it, never a zero texture
    // that the painter would divide by.
    answer(&mut a, &ctx, b"<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"0\" height=\"0\"><rect width=\"8\" height=\"8\" fill=\"#0a5\"/></svg>");
    let sizes = drawn(&ctx);
    assert!(sizes.iter().all(|[w, h]| *w > 0 && *h > 0), "{sizes:?}");
    // An SVG that says a vast size with no viewBox: drawn at the list's own square, not the
    // SVG's own (nothing the size of a poster is ever made of one).
    answer(&mut a, &ctx, b"<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"999999\" height=\"999999\"><rect width=\"999999\" height=\"999999\" fill=\"#0a5\"/></svg>");
    let sizes = drawn(&ctx);
    assert!(sizes.iter().all(|[w, h]| *w < 100 && *h < 100), "{sizes:?}");
}

/// Issue #421: a contact with a photo and no address shows it in People, in the list, as a card
/// and opened (photos were looked up by address alone; only the contact form showed it).
#[test]
fn a_contact_with_no_address_shows_its_photo() {
    let (mut a, _) = app("people-photo-no-address");
    let ctx = egui::Context::default();
    let mut png = Vec::new();
    image::RgbaImage::from_pixel(8, 8, image::Rgba([40, 40, 200, 255]))
        .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
        .unwrap();
    let photo = format!("PHOTO;ENCODING=b;TYPE=PNG:{}", mailcraft_engine::model::base64::encode(&png));
    let p = a.session.pim_mut("sample");
    let book = p.books.first().map(|b| b.id.clone()).unwrap_or_default();
    // No one else: the list has no address to look up at all.
    p.cards = vec![StoredCard {
        book,
        card: Card { uid: "plumber".into(), name: "Plumber".into(), extra: vec![photo], ..Default::default() },
        ..Default::default()
    }];
    a.session.pim_revision += 1;
    a.run("view.people", json!({}));
    let drawn = |a: &mut MailApp, view, person: Option<&str>| {
        a.ui.people_view = view;
        a.ui.person = person.map(str::to_string);
        for _ in 0..3 {
            frame(&ctx, a, vec![]);
        }
        let photo = ctx.tex_manager().read().allocated().find(|(_, m)| m.name == "photo:contact plumber").map(|(id, _)| *id);
        let input = RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1280.0, 800.0))), ..Default::default() };
        let mut out = ctx.run_ui(input, |ui| a.ui(ui));
        out.textures_delta.clear();
        out.shapes.iter().filter(|s| s.shape.texture_id() == photo.unwrap_or_default() && photo.is_some()).count()
    };
    assert_eq!(drawn(&mut a, crate::people::PeopleView::People, None), 1, "in the list");
    assert_eq!(drawn(&mut a, crate::people::PeopleView::People, Some("plumber")), 2, "and opened");
    assert_eq!(drawn(&mut a, crate::people::PeopleView::Cards, None), 1, "and as a card, where the list is hidden");
}

/// Issue #430: a message to many people shows To and Cc on one line each, as many as fit and
/// "+N more"; a click on that unfolds both, all of them, and "Show fewer" folds them again. A
/// list that fits is shown whole, with neither.
#[test]
fn a_long_to_and_cc_start_folded_to_a_line() {
    let (mut a, _) = app("people-folded");
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    let to: Vec<EmailAddress> = (0..38).map(|i| EmailAddress::new(format!("Reader {i}"), format!("reader{i}@example.org"))).collect();
    let d = mailcraft_engine::mime::Draft {
        subject: "Plans".into(),
        body: "See you there.".into(),
        to,
        cc: vec![EmailAddress::new("Team", "team@example.org")],
        ..Default::default()
    };
    let raw = mailcraft_engine::mime::build(&d, &EmailAddress::new("Pat", "pat@example.org"), NOW, "<many@x>").unwrap();
    let key = with_raw(&mut a, 9951, &raw);
    a.run("list.open", json!({"key": key.to_id()}));
    let readers = |a: &mut MailApp| -> Vec<egui::Rect> {
        let texts = drawn_text(&ctx, a, egui::vec2(1280.0, 800.0));
        texts.into_iter().filter(|d| d.text.starts_with("Reader ")).map(|d| d.rect).collect()
    };
    let more = |nodes: &[Named]| nodes.iter().find(|n| n.name().is_some_and(|x| x.starts_with('+') && x.ends_with(" more"))).cloned();
    for _ in 0..3 {
        shown(&ctx, &mut a, vec![]);
    }
    let folded = readers(&mut a);
    assert!(!folded.is_empty() && folded.len() < 38, "some, not all: {}", folded.len());
    let top = folded[0].center().y;
    assert!(folded.iter().all(|r| (r.center().y - top).abs() < 2.0), "on one line: {folded:?}");
    let nodes = shown(&ctx, &mut a, vec![]);
    let link = more(&nodes).expect("+N more");
    assert_eq!(link.name(), Some(format!("+{} more", 38 - folded.len()).as_str()));
    assert!(says(&nodes, "Team"), "the Cc, which fits, whole");
    // "To:" and "Cc:" apart from the names after them, semibold (issue #514).
    for label in ["To:", "Cc:"] {
        let texts = drawn_text(&ctx, &mut a, egui::vec2(1280.0, 800.0));
        let wide = texts.iter().find(|d| d.text == label).map(|d| d.rect.width()).expect(label);
        let font = crate::theme::semibold(crate::sizes::CAPTION);
        let semibold = ctx.fonts_mut(|f| f.layout_no_wrap(label.into(), font, egui::Color32::WHITE).size().x);
        assert!((wide - semibold).abs() < 0.1, "{label}: {wide} {semibold}");
    }

    click(&ctx, &mut a, link.centre().unwrap());
    let nodes = shown(&ctx, &mut a, vec![]);
    assert_eq!(readers(&mut a).len(), 38, "all of them, unfolded");
    assert!(more(&nodes).is_none(), "{nodes:?}");
    let fewer = nodes.iter().find(|n| n.name() == Some("Show fewer")).expect("Show fewer").centre().unwrap();
    click(&ctx, &mut a, fewer);
    frame(&ctx, &mut a, vec![]);
    assert_eq!(readers(&mut a).len(), folded.len(), "folded again");

    // A few people: all of them, nothing to unfold.
    open_message(
        &mut a,
        &EmailAddress::new("Pat", "pat@example.org"),
        (0..3).map(|i| EmailAddress::new(format!("Reader {i}"), format!("r{i}@example.org"))).collect(),
    );
    for _ in 0..3 {
        shown(&ctx, &mut a, vec![]);
    }
    let nodes = shown(&ctx, &mut a, vec![]);
    assert_eq!(readers(&mut a).len(), 3);
    assert!(more(&nodes).is_none() && !says(&nodes, "Show fewer"));
}
