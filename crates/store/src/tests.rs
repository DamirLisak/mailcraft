use mailcraft_model::{Flag, Flags};

use super::*;

mod changes;
mod counts;
mod flagging;
mod folder_uids;
mod lists;
mod memory;
mod merging;
mod pages;
pub(crate) mod process;
pub(crate) mod random;
mod scratch;

/// The folders a test made ([`scratch`]), removed when its thread ends, whether the test passed
/// or failed (after the test's own values, its stores among them, have gone).
#[derive(Default)]
struct Scratch(Vec<PathBuf>);

impl Drop for Scratch {
    fn drop(&mut self) {
        for folder in &self.0 {
            // Leftovers in the temporary folder are harmless; a failed clean-up isn't a failed test.
            let _ = fs::remove_dir_all(folder);
        }
    }
}

thread_local!(static SCRATCH: std::cell::RefCell<Scratch> = std::cell::RefCell::default());

/// A folder for the test, `mailcraft-<name>-<pid>-<n>` in the temporary folder (not made yet): what
/// a run before left there is removed now, and the folder with all in it once the test is over.
/// Asked again for the same name, a test gets a folder of its own each time: a cache it made in
/// the first is still open, and could write in the folder as it was removed.
pub(crate) fn scratch(name: &str) -> PathBuf {
    let before = SCRATCH.with(|s| s.borrow().0.len());
    let folder = std::env::temp_dir().join(format!("mailcraft-{name}-{}-{before}", std::process::id()));
    let _ = fs::remove_dir_all(&folder);
    SCRATCH.with(|s| s.borrow_mut().0.push(folder.clone()));
    folder
}

/// Files handed to other apps go in a folder of the user's own, made when missing; on Linux
/// and the BSDs not in the shared /tmp, and owner-only.
#[test]
fn scratch_folders_are_the_users_own() {
    let a = scratch_dir("test-scratch").unwrap();
    assert!(a.is_dir());
    assert_eq!(scratch_dir("test-scratch"), Some(a.clone()), "the same folder each time");
    if cfg!(all(unix, not(target_os = "macos"))) {
        assert!(!a.starts_with("/tmp"), "{}", a.display());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let parent = a.parent().unwrap();
            assert_eq!(fs::metadata(parent).unwrap().permissions().mode() & 0o777, 0o700);
        }
    }
    let _ = fs::remove_dir(&a);
}

pub(crate) fn temp_store(name: &str) -> Store {
    let dir = scratch(&format!("store-{name}"));
    Store::open(dir).unwrap()
}

fn msg(uid: u32, seen: bool) -> Summary {
    Summary {
        key: MessageKey { account: "a1".into(), folder: "INBOX".into(), validity: 3, uid },
        subject: format!("m{uid}"),
        flags: Flags { seen, ..Default::default() },
        ..Default::default()
    }
}

/// An import adding folders as they finish while the window writes counts: every folder is
/// kept, with the counts last set for it.
#[test]
fn folder_upserts_and_counts_interleaved_lose_nothing() {
    let s = temp_store("upserts");
    let folder = |i: usize| Folder { account: "a1".into(), path: format!("F{i}"), delimiter: Some('/'), total: 1, ..Default::default() };
    s.save_folders("a1", &[folder(0)]).unwrap();
    std::thread::scope(|scope| {
        scope.spawn(|| {
            for i in 1..120 {
                s.upsert_folder("a1", &folder(i)).unwrap();
            }
        });
        scope.spawn(|| {
            for n in 0..120u32 {
                s.update_folder_counts("a1", &[("F0".into(), n % 3, n + 1)]).unwrap();
            }
        });
    });
    let list = s.load_folders("a1").unwrap();
    assert_eq!(list.len(), 120, "{:?}", list.iter().map(|f| &f.path).collect::<Vec<_>>());
    assert_eq!((list[0].unread, list[0].total), (119 % 3, 120));
    // Upserted again (a folder the import finished twice): only its counts change.
    s.upsert_folder("a1", &Folder { total: 7, unread: 2, role: mailcraft_model::FolderRole::Trash, ..folder(5) }).unwrap();
    let f5 = s.load_folders("a1").unwrap().into_iter().find(|f| f.path == "F5").unwrap();
    assert_eq!((f5.total, f5.unread, f5.role), (7, 2, mailcraft_model::FolderRole::Other));
    // Counts for a folder the list doesn't have add nothing.
    s.update_folder_counts("a1", &[("Gone".into(), 1, 1)]).unwrap();
    assert_eq!(s.load_folders("a1").unwrap().len(), 120);
}

#[test]
fn accounts_folders_and_state_round_trip() {
    let s = temp_store("rt");
    assert!(s.load_accounts().unwrap().is_empty());
    let acc = AccountConfig { id: "a1".into(), email: "z@x".into(), ..Default::default() };
    s.save_accounts(std::slice::from_ref(&acc)).unwrap();
    assert_eq!(s.load_accounts().unwrap(), vec![acc]);

    let f = Folder { account: "a1".into(), path: "Projets/Caf&AOk-".into(), delimiter: Some('/'), ..Default::default() };
    s.save_folders("a1", std::slice::from_ref(&f)).unwrap();
    assert_eq!(s.load_folders("a1").unwrap(), vec![f]);

    let st = FolderState { validity: 3, uid_next: 10, highest_modseq: 77, messages: vec![msg(9, false).into(), msg(4, true).into()], window: 0 };
    s.save_folder("a1", "INBOX", &st).unwrap();
    let back = s.load_folder("a1", "INBOX").unwrap();
    assert_eq!(back, st);
    assert_eq!(back.unread(), 1);

    let k = &st.messages[0].key;
    assert!(!s.has_body(k));
    s.write_body(k, b"Subject: x\r\n\r\nhi").unwrap();
    assert_eq!(s.read_body(k).unwrap(), b"Subject: x\r\n\r\nhi");
    assert_eq!(s.cached_bodies("a1", "INBOX", 3), vec![9]);
    s.clear_folder("a1", "INBOX").unwrap();
    assert!(!s.has_body(k));
    assert_eq!(s.load_folder("a1", "INBOX").unwrap(), FolderState::default());
    s.remove_account("a1").unwrap();
}

#[test]
fn damaged_files_start_fresh() {
    let s = temp_store("bad");
    fs::write(s.root().join("accounts.json"), b"{not json").unwrap();
    assert!(s.load_accounts().unwrap().is_empty());
    assert!(s.root().join("accounts.json.bad").exists());
}

#[test]
fn ops_apply_locally_and_persist() {
    let s = temp_store("ops");
    let st = FolderState {
        validity: 3,
        uid_next: 10,
        highest_modseq: 0,
        messages: vec![msg(9, false).into(), msg(4, false).into(), msg(2, false).into()],
        window: 0,
    };
    s.save_folder("a1", "INBOX", &st).unwrap();
    let k9 = st.messages[0].key.clone();
    let k4 = st.messages[1].key.clone();

    let changed = s.apply_op("a1", &Op::SetFlag { keys: vec![k9.clone()], flag: Flag::Seen, on: true }).unwrap();
    assert_eq!(changed, vec!["INBOX".to_string()]);
    assert!(s.load_folder("a1", "INBOX").unwrap().find(9).unwrap().flags.seen);

    s.apply_op("a1", &Op::Move { keys: vec![k4.clone()], to: "Archive".into() }).unwrap();
    assert!(s.load_folder("a1", "INBOX").unwrap().find(4).is_none());

    s.write_body(&k9, b"x").unwrap();
    s.apply_op("a1", &Op::Expunge { keys: vec![k9.clone()] }).unwrap();
    assert!(!s.has_body(&k9));
    assert_eq!(s.load_folder("a1", "INBOX").unwrap().messages.len(), 1);

    // A stale key (old UIDVALIDITY) changes nothing.
    let mut stale = st.messages[2].key.clone();
    stale.validity = 1;
    s.apply_op("a1", &Op::Expunge { keys: vec![stale] }).unwrap();
    assert_eq!(s.load_folder("a1", "INBOX").unwrap().messages.len(), 1);

    let ops = vec![Op::Move { keys: vec![k4], to: "Archive".into() }];
    s.save_ops("a1", &ops).unwrap();
    assert_eq!(s.load_ops("a1").unwrap(), ops);
    s.save_ops("a1", &[]).unwrap();
    assert!(s.load_ops("a1").unwrap().is_empty());
}

#[test]
fn folder_ops_move_caches_with_folders() {
    let s = temp_store("folders");
    let f = |p: &str| Folder {
        account: "a1".into(),
        path: p.into(),
        delimiter: Some('/'),
        role: mailcraft_model::FolderRole::from_name(p, Some('/')),
        selectable: true,
        ..Default::default()
    };
    s.save_folders("a1", &[f("INBOX"), f("Projects"), f("Projects/Film")]).unwrap();
    let film = MessageKey { account: "a1".into(), folder: "Projects/Film".into(), validity: 3, uid: 9 };
    s.save_folder(
        "a1",
        "Projects/Film",
        &FolderState { validity: 3, uid_next: 10, highest_modseq: 0, messages: vec![msg(9, false).into()], window: 0 },
    )
    .unwrap();
    s.write_body(&film, b"Subject: x\r\n\r\nfilm").unwrap();

    assert_eq!(s.apply_op("a1", &Op::CreateFolder { path: "Clients".into() }).unwrap(), vec!["Clients".to_string()]);
    // Creating twice keeps one.
    s.apply_op("a1", &Op::CreateFolder { path: "Clients".into() }).unwrap();
    assert_eq!(s.load_folders("a1").unwrap().iter().filter(|f| f.path == "Clients").count(), 1);

    // Renaming moves the subfolder and its cached mail along.
    let changed = s.apply_op("a1", &Op::RenameFolder { from: "Projects".into(), to: "Clients/Work".into() }).unwrap();
    assert_eq!(changed, vec!["Clients/Work".to_string(), "Clients/Work/Film".to_string()]);
    let paths: Vec<String> = s.load_folders("a1").unwrap().into_iter().map(|f| f.path).collect();
    assert!(paths.contains(&"Clients/Work/Film".to_string()) && !paths.contains(&"Projects".to_string()), "{paths:?}");
    let moved = s.load_folder("a1", "Clients/Work/Film").unwrap();
    assert_eq!(moved.messages.len(), 1);
    assert_eq!(s.read_body(&moved.messages[0].key).unwrap(), b"Subject: x\r\n\r\nfilm");
    assert!(s.load_folder("a1", "Projects/Film").unwrap().messages.is_empty());

    // Deleting takes the subfolders and their caches.
    s.apply_op("a1", &Op::DeleteFolder { path: "Clients/Work".into() }).unwrap();
    let paths: Vec<String> = s.load_folders("a1").unwrap().into_iter().map(|f| f.path).collect();
    assert_eq!(paths, vec!["INBOX".to_string(), "Clients".to_string()]);
    assert!(!s.has_body(&moved.messages[0].key));
}

#[test]
fn outbox_queues_and_forgets() {
    let s = temp_store("outbox");
    assert!(s.outbox("a1").is_empty());
    let item = |id, queued| OutboxItem { id, from: "z@x".into(), recipients: vec!["a@y".into()], queued, ..Default::default() };
    s.outbox_add("a1", &item(7, 20), b"Subject: later\r\n\r\nx").unwrap();
    s.outbox_add("a1", &item(3, 10), b"Subject: first\r\n\r\nx").unwrap();
    let ids: Vec<u64> = s.outbox("a1").iter().map(|i| i.id).collect();
    assert_eq!(ids, vec![3, 7], "oldest first");
    let mut i = s.outbox("a1")[0].clone();
    i.attempts = 2;
    i.error = Some("offline".into());
    s.outbox_update("a1", &i).unwrap();
    assert_eq!(s.outbox("a1")[0], i);
    assert_eq!(s.outbox_raw("a1", 7).unwrap(), b"Subject: later\r\n\r\nx");
    s.outbox_remove("a1", 3).unwrap();
    assert_eq!(s.outbox("a1").len(), 1);
    // Damaged bookkeeping is skipped, not fatal.
    fs::write(s.root().join("a1").join("outbox").join("9.json"), b"{nope").unwrap();
    assert_eq!(s.outbox("a1").len(), 1);
}

#[test]
fn hostile_names_stay_inside_the_root() {
    let s = temp_store("names");
    let key = MessageKey { account: "../../etc".into(), folder: "..\\..\\x".into(), validity: 1, uid: 1 };
    let p = s.body_path(&key);
    assert!(p.starts_with(s.root()));
    assert!(!p.to_string_lossy().contains(".."));
}

/// Message sources read are counted, across the cache's clones (a search that needs none can be
/// shown to read none); lists, flags and listing the cached mail read none.
#[test]
fn message_sources_read_are_counted() {
    let s = Store::memory();
    let key = MessageKey { account: "a1".into(), folder: "INBOX".into(), validity: 1, uid: 1 };
    s.write_body(&key, b"Subject: x\r\n\r\nx").unwrap();
    s.save_folder("a1", "INBOX", &FolderState { validity: 1, ..Default::default() }).unwrap();
    let _ = s.load_folder("a1", "INBOX").unwrap();
    assert!(s.has_body(&key));
    assert_eq!(s.cached_bodies("a1", "INBOX", 1), [1]);
    assert_eq!(s.reads(), 0);
    let other = s.clone();
    assert!(other.read_body(&key).is_some());
    assert!(s.read_body(&MessageKey { uid: 2, ..key.clone() }).is_none());
    assert_eq!((s.reads(), other.reads()), (2, 2));
    assert_eq!(Store::memory().reads(), 0, "a cache of its own counts its own");
}

/// A store that fails says so: a source that isn't kept is told from one that can't be read, and
/// the changes waiting for the server aren't written over when they can't be read.
#[test]
fn a_failing_store_says_so_and_writes_nothing_over() {
    let s = Store::failing();
    let st = FolderState { validity: 3, uid_next: 10, messages: vec![msg(9, false).into()], ..Default::default() };
    s.save_folder("a1", "INBOX", &st).unwrap();
    let k9 = st.messages[0].key.clone();
    s.write_body(&k9, b"x").unwrap();
    let missing = MessageKey { uid: 4, ..k9.clone() };
    assert_eq!(s.load_body(&missing).unwrap(), None, "not kept: no error");
    let waiting = vec![Op::Move { keys: vec![k9.clone()], to: "Archive".into() }];
    s.save_ops("a1", &waiting).unwrap();

    s.fail(Some(".eml"), None);
    assert!(s.load_body(&k9).is_err() && s.load_body(&missing).is_err());
    assert!(s.load_folder("a1", "INBOX").is_ok(), "only what ends so fails");
    s.fail(Some("ops.json"), None);
    assert!(s.add_op("a1", Op::Expunge { keys: vec![k9.clone()] }).is_err());
    assert!(s.remove_op("a1", &waiting[0]).is_err());
    s.fail(None, Some("state.json"));
    assert!(s.save_folder("a1", "INBOX", &FolderState::default()).is_err());
    assert!(s.apply_op("a1", &Op::Expunge { keys: vec![k9.clone()] }).is_err());

    s.fail(None, None);
    assert_eq!(s.load_ops("a1").unwrap(), waiting);
    assert_eq!(s.load_folder("a1", "INBOX").unwrap(), st);
    assert_eq!(s.load_body(&k9).unwrap().as_deref(), Some(&b"x"[..]));
}

/// The sources of a folder past a number go, read as numbers (10 is past 9), in one change, and
/// only that folder's under that validity; a batch and the document naming it go in together.
#[test]
fn sources_past_a_number_are_dropped_by_number() {
    for packed in [false, true] {
        let dir = scratch(&format!("drop-from-{packed}"));
        let s = if packed { Store::open_packed(dir.join("app"), dir.join("Files")).unwrap() } else { Store::open(&dir).unwrap() };
        let key = |folder: &str, validity: u32, uid: u32| MessageKey { account: "a1".into(), folder: folder.into(), validity, uid };
        let batch =
            [2, 9, 10, 11, 100].iter().map(|u| (key("INBOX", 1, *u), Store::prepare(s.packs("a1"), format!("Subject: {u}\r\n\r\nx").into_bytes())));
        let mut bodies: Vec<_> = batch.collect();
        bodies.push((key("INBOX", 2, 50), Store::prepare(s.packs("a1"), b"Subject: v2\r\n\r\nx".to_vec())));
        bodies.push((key("Sent", 1, 50), Store::prepare(s.packs("a1"), b"Subject: sent\r\n\r\nx".to_vec())));
        s.write_batch("a1", bodies, vec![("import.json", br#"{"version":1}"#.to_vec())], 0).unwrap();
        assert_eq!(s.load_account_doc::<serde_json::Value>("a1", "import.json").unwrap(), serde_json::json!({"version": 1}));
        assert_eq!(s.load_account_doc_bytes("a1", "import.json").unwrap().as_deref(), Some(&br#"{"version":1}"#[..]));
        assert_eq!(s.load_account_doc_bytes("a1", "gone.json").unwrap(), None);
        assert_eq!(s.drop_bodies_from("a1", "INBOX", 1, 10).unwrap(), 3, "{packed}");
        let mut left = s.cached_bodies("a1", "INBOX", 1);
        left.sort_unstable();
        assert_eq!(left, [2, 9], "{packed}");
        assert!(s.has_body(&key("INBOX", 2, 50)) && s.has_body(&key("Sent", 1, 50)), "{packed}: others stay");
        assert_eq!(s.drop_bodies_from("a1", "INBOX", 1, 10).unwrap(), 0);
        assert_eq!(s.drop_bodies_from("a1", "Nowhere", 1, 1).unwrap(), 0);
        drop(s);
    }
}

/// Turning online-only on with one of the account's files unreadable leaves it all where it was,
/// and says so. That file was left behind unread and its only copy removed with the rest (its
/// changes waiting for the server among what could go).
#[test]
fn online_only_with_a_file_that_cant_be_read_keeps_it() {
    let s = Store::failing();
    s.save_folder("a1", "INBOX", &FolderState { validity: 3, uid_next: 2, messages: vec![msg(1, false).into()], ..Default::default() }).unwrap();
    s.save_ops("a1", &[Op::SetFlag { keys: vec![msg(1, false).key], flag: Flag::Seen, on: true }]).unwrap();
    s.fail(Some("ops.json"), None);
    assert!(s.set_online_only("a1", true).is_err());
    // Files are moved one at a time: the one read last failing, those moved before it go again.
    let dir = s.account_dir("a1");
    let listed = s.files.main.walk(&dir);
    let (Some(first), Some(last)) = (listed.first(), listed.last()) else { panic!("{listed:?}") };
    let last_name = last.file_name().unwrap().to_string_lossy().to_string();
    assert!(!first.ends_with(&last_name), "{listed:?}");
    s.fail(Some(&last_name), None);
    assert!(s.set_online_only("a1", true).is_err());
    assert!(s.files.held.walk(&dir).is_empty(), "nothing of it is left in memory");
    s.fail(None, None);
    assert!(!s.is_online_only("a1"));
    assert_eq!((s.load_ops("a1").unwrap().len(), s.load_folder("a1", "INBOX").unwrap().messages.len()), (1, 1), "still there");
    // Readable again, all of it goes over.
    s.set_online_only("a1", true).unwrap();
    assert_eq!((s.load_ops("a1").unwrap().len(), s.load_folder("a1", "INBOX").unwrap().messages.len()), (1, 1));
}

/// The bounded read goes through the store's own files ([`Files::len`]), not the disk alone: a
/// memory cache's document has a size and reads in, an oversized one is set aside through the
/// store, and a failing one's fault is met here as at a read.
#[test]
fn the_bounded_read_reads_every_store_the_same() {
    // A memory cache: saved, read back in bounds — the diskless path the browser holds.
    let m = Store::memory();
    m.save_doc("icons.json", &serde_json::json!({ "kept": true })).unwrap();
    let v: serde_json::Value = m.load_doc_bounded("icons.json", 1 << 20).unwrap();
    assert_eq!(v["kept"], true, "the memory document read back");

    // An oversized memory document: set aside, read as nothing — through the store, not the
    // disk (a `memory` store has no disk file to check).
    let m2 = Store::memory();
    m2.save_doc("icons.json", &"A".repeat(2 << 20)).unwrap();
    let v2: serde_json::Value = m2.load_doc_bounded("icons.json", 1 << 20).unwrap();
    assert!(v2.is_null(), "the oversized memory document read as nothing");
    let Files::Memory(files, _) = &m2.files.main else { panic!("a memory store") };
    let held = files.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    assert!(!held.contains_key(&m2.root().join("icons.json")), "the oversized one out of the map");
    assert!(held.contains_key(&m2.root().join("icons.json.bad")), "set aside through the store");
    drop(held);

    // A failing store's read fault reaches the bounded loader, as it reaches a plain read.
    let f = Store::failing();
    f.save_doc("icons.json", &serde_json::json!({ "kept": true })).unwrap();
    f.fail(Some("icons.json"), None);
    let e = f.load_doc_bounded::<serde_json::Value>("icons.json", 1 << 20).expect_err("the fault met");
    assert!(e.to_string().contains("failed on purpose"), "{e}");
    // And the same store without the fault reads it fine.
    f.fail(None, None);
    let v3: serde_json::Value = f.load_doc_bounded("icons.json", 1 << 20).unwrap();
    assert_eq!(v3["kept"], true);
}

/// A packed cache's bounded read holds a document to its decoded size, held only as far as the
/// reading reaches: a highly compressible entry inside a data file (its bytes as kept stand far
/// under what a parse of it would hold) can't get past the bound because of its kept bytes.
/// Every entry here is in the account's own data file ([`Place::In`], where entries are packed).
#[test]
fn packed_bounded_read_holds_the_decoded_size_whatever_the_kept_bytes_say() {
    let root = crate::tests::scratch("store-packed-bounded");
    let store = Store::open_packed(&root, &root).unwrap();
    let path = root.join("a1").join("icons.json");
    let max = 1 << 20;

    // A whole entry, compressed: three megabytes of one letter stand as some bytes in the data
    // file — under the bound by its own length, over it by what they decode to.
    store.save_account_doc("a1", "icons.json", &"A".repeat(3 << 20)).unwrap();
    let e = store.files.main.read_bounded(&path, max).expect_err("the decoded size held");
    assert_eq!(e.kind(), io::ErrorKind::FileTooLarge, "{e}");
    // The same file read without the bound (its own reader's) reads back as it was written.
    assert_eq!(store.load_account_doc::<String>("a1", "icons.json").unwrap().len(), 3 << 20);

    // An entry in pieces, compressed: two megabytes of mostly quiet text stand as some pieces
    // of kilobytes — still far under the bound as kept, over it decoded.
    let mut noisy = Vec::with_capacity(2 << 20);
    for i in 0..512 {
        noisy.extend((0..128).map(|b| (((i * 7 + b) % 94) as u8) + 33));
        noisy.resize(noisy.len() + 3968, b'0');
    }
    let noisy = String::from_utf8(noisy).unwrap();
    store.save_account_doc("a1", "icons.json", &noisy).unwrap();
    let e = store.files.main.read_bounded(&path, max).expect_err("the decoded size held across the pieces");
    assert_eq!(e.kind(), io::ErrorKind::FileTooLarge, "{e}");
    // And read without the bound, back whole.
    assert_eq!(store.load_account_doc::<String>("a1", "icons.json").unwrap(), noisy);

    // A valid one just under the bound reads back bounded, whole and unharmed (the same bytes
    // the store's own unbounded read gives).
    let almost = "A".repeat((max - 2048) as usize);
    store.save_account_doc("a1", "icons.json", &almost).unwrap();
    let whole = store.load_account_doc_bytes("a1", "icons.json").unwrap().unwrap_or_default();
    assert_eq!(store.files.main.read_bounded(&path, max).unwrap(), whole);
}

/// The bounded disk read judges what it read, not what the file was said to hold: the reader
/// is held to the bound as it is read (a chunk at a time), so a file that grew past its
/// `metadata` — or was replaced by one — between the sizing and the reading can't read whole
/// whatever its own head said (there is no sizing beside the reading at all).
#[test]
fn the_bounded_disk_read_holds_what_it_actually_reads() {
    use std::io::Read;
    /// A "file" that was sized small (a reader whose metadata any stat would have trusted) and
    /// then grew: its every read yields `CHUNK` more than anything said it held.
    struct GrewAfterItsSizing(u32);
    const CHUNK: usize = 4096;
    const GROWN_TO: usize = 50;
    impl Read for GrewAfterItsSizing {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            if self.0 >= GROWN_TO as u32 {
                return Ok(0);
            }
            self.0 += 1;
            let n = buf.len().min(CHUNK);
            buf[..n].fill(b'x');
            Ok(n)
        }
    }
    // Read in bounds, it is cut at the bound it was given: at most one byte past it is ever
    // held — what a proof of "over" needs, not a chunk's worth the reader was handed. (The
    // bound is judged by the read itself, [`read_bounded_settled`]; `held` hands the proof.)
    let held = crate::files::held(GrewAfterItsSizing(0), 100_000).unwrap();
    assert!(held.len() > 100_000, "the reading stopped just past the bound: {}", held.len());
    assert_eq!(held.len(), 100_001, "only the proof was read in: {}", held.len());
    assert_eq!(held[0], b'x');
    assert_eq!(crate::files::held(GrewAfterItsSizing(0), 0).unwrap().len(), 1, "a bound of none still takes its one proof byte");
    assert_eq!(crate::files::held(GrewAfterItsSizing(0), u64::MAX).unwrap().len(), GROWN_TO * CHUNK, "a bound of everything holds it whole");
    assert_eq!(crate::files::held(GrewAfterItsSizing(0), 3).unwrap().len(), 4, "an exact-overrun bound: max + 1, held and said");
    // The same reader, a bound that holds it whole: everything it grew to, and only that.
    let held = crate::files::held(GrewAfterItsSizing(0), GROWN_TO as u64 * CHUNK as u64).unwrap();
    assert_eq!(held.len(), GROWN_TO * CHUNK);

    /// A "file" that can hand a great deal in one read (more than the reader's chunk holds),
    /// and that says what it was handed: the reader is given only what the bound still lacks,
    /// never the whole buffer when one byte would do.
    struct Generous {
        given: Arc<Mutex<usize>>,
    }
    impl Read for Generous {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            *self.given.lock().unwrap_or_else(std::sync::PoisonError::into_inner) += buf.len();
            let n = buf.len();
            buf[..n].fill(b'y');
            Ok(n)
        }
    }
    let given = Arc::new(Mutex::new(0));
    // One byte over the bound: exactly one byte asked for, exactly one held.
    let h = crate::files::held(Generous { given: Arc::clone(&given) }, 0).unwrap();
    assert_eq!(h.len(), 1);
    assert_eq!(*given.lock().unwrap_or_else(std::sync::PoisonError::into_inner), 1, "only the proof byte was handed");
    // Well under the bound, a generous reader: the reader is handed the bound's remainder (a
    // chunk at most) at a time, never all of its buffer for nothing.
    let given = Arc::new(Mutex::new(0));
    let h = crate::files::held(Generous { given: Arc::clone(&given) }, 100_000).unwrap();
    assert_eq!(h.len(), 100_001);
    let handed = *given.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    assert!(handed <= 100_001, "nothing beyond the bound was asked for: {handed}");
}

/// The bound holds the reader's memory as it holds its bytes: what the reading reserves
/// ([`held`]'s exact reservations, never a doubling past the bound) stays at what the bound's
/// own size asks, its proof byte beside — a proof arriving on a full power-of-two cannot cost
/// the whole chunk's capacity again, and no `u64` bound is turned into a `usize` unasked.
#[test]
fn the_bounded_read_holds_its_reservation_to_the_bound() {
    use std::io::Read;
    /// A "file" that answers every read with exactly what it was asked for (while it lasts).
    struct Exact(u64);
    impl Read for Exact {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            let taken = buf.len().min(self.0 as usize);
            buf[..taken].fill(b'z');
            self.0 -= taken as u64;
            Ok(taken)
        }
    }
    // The bound's own size, read whole: its reservation is the bound's own and its proof
    // byte — no doubling beside it. The ordinary geometric growth put a 2 MiB beside a full
    // 1 MiB `Vec` for one byte; exact reservation asks for what the reading needs alone.
    for max in [(1 << 20) as u64, (1 << 21) as u64, (1 << 22) as u64] {
        let h = crate::files::held(Exact(max), max).unwrap();
        assert_eq!(h.len() as u64, max);
        assert!(h.capacity() <= max as usize + 1, "a {} bound reserved {}", max, h.capacity());
    }
    // The proof byte past a full bound: held, and the reservation still the bound's own room.
    let h = crate::files::held(Exact((1 << 20) as u64 + 1), (1 << 20) as u64).unwrap();
    assert_eq!(h.len() as u64, (1 << 20) as u64 + 1);
    assert!(h.capacity() <= (1 << 20) as usize + 1, "the proof byte doubled the room: {}", h.capacity());
    // `max = 0`: one proof byte, and nothing to grow into.
    let h = crate::files::held(Exact(5), 0).unwrap();
    assert_eq!(h.len(), 1);
    assert_eq!(h.capacity(), 1, "a proof of one byte cost one byte's room");
}

/// A packed cache's root document (a plain file beside the data files) is read by the same
/// bounded reader a plain store's is: held as it is read — a file that grows or is replaced
/// while it was being read is cut at the bound too (its `metadata` is never asked, so nothing
/// it grew to stands judged on what it was), and over the bound it is set aside as a too-big
/// one ([`FileTooLarge`]; the Windows "access denied" retry is the same read's own).
#[test]
fn the_packed_root_read_is_held_as_it_is_read_whoever_grew_it() {
    let root = crate::tests::scratch("store-packed-root-held");
    let store = Store::open_packed(&root, &root).unwrap();
    let path = root.join("icons.json");
    let max: u64 = 1 << 20;

    // Exactly `max` bytes of valid JSON, one whitespace proof byte past it: a parse of the
    // `max` a cut carries would take the document for whole — the read says over *itself*
    // ([`read_bounded_settled`]'s own judgment, shared by the pack's read), and the bounded
    // loader behind it sets the file aside instead of parsing the cut.
    store.save_doc("icons.json", &"B".repeat((max - 2) as usize)).unwrap();
    std::fs::write(&path, format!("\"{}\" ", "B".repeat((max - 2) as usize)).as_bytes()).unwrap();
    let e = crate::files::read_bounded_settled(&path, max).expect_err("the proof byte is over, not data");
    assert_eq!(e.kind(), io::ErrorKind::FileTooLarge, "{e}");
    let e = store.files.main.read_bounded(&path, max).expect_err("the pack's own read judges the same");
    assert_eq!(e.kind(), io::ErrorKind::FileTooLarge, "{e}");
    let v: String = store.load_doc_bounded("icons.json", max).unwrap();
    assert!(v.is_empty(), "the too-big one set aside as none, not parsed from the cut");
    assert!(root.join("icons.json.bad").exists(), "quarantined as .json.bad");

    // A valid one, at the bound exactly (no byte past it), reads back whole through both.
    store.save_doc("icons.json", &"B".repeat((max - 2) as usize)).unwrap();
    let whole = crate::files::read_bounded_settled(&path, max).unwrap();
    assert_eq!(whole.len() as u64, max, "the bound's own size is no overrun");
    assert_eq!(store.files.main.read_bounded(&path, max).unwrap(), whole);
}

/// The bounded read of a document goes through the store's own files everywhere: a data file's
/// oversized one (here a root document, which a packed cache keeps on the disk beside it) is
/// set aside and read as nothing on the size its own place gives.
#[test]
fn packed_bounded_read_never_reads_an_oversized_document_whole() {
    let root = crate::tests::scratch("store-packed-bounded-root");
    let store = Store::open_packed(&root, &root).unwrap();
    let oversized = "A".repeat(3 << 20);
    store.save_doc("icons.json", &oversized).unwrap();
    let v: String = store.load_doc_bounded("icons.json", 1 << 20).unwrap();
    assert!(v.is_empty(), "the oversized one read as nothing");
    assert!(root.join("icons.json.bad").exists(), "set aside whole");
}

/// Found in review of GHSA-8cfv-w723-3rmf: a document read whatever its size. One past the
/// most asked for isn't read: an error, never taken for none (whoever reads it would write over
/// it); one missing is none.
#[test]
fn a_document_past_its_size_isnt_read() {
    let s = Store::memory();
    s.save_doc("kept.json", &vec!["a".repeat(64)]).unwrap();
    assert!(s.load_doc_at_most::<Vec<String>>("kept.json", 16).is_err());
    assert_eq!(s.load_doc_at_most::<Vec<String>>("kept.json", 1 << 10).unwrap().len(), 1);
    assert!(s.load_doc_at_most::<Vec<String>>("none.json", 16).unwrap().is_empty());
}
