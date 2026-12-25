//! How long the IMAP index takes with a large mailbox, for `docs/benchmarks.md`:
//! `cargo test --release -p nimbra-core --lib bench_ -- --ignored --nocapture --test-threads=1`.

use super::tests::{entry, offline_client};
use super::*;
use crate::bench::{self, LABELS, timed};

fn folders() -> Vec<Folder> {
    let mut folders = vec![
        Folder::own("INBOX", Role::Inbox),
        Folder::own("Sent", Role::Sent),
        Folder::own("Archive", Role::Archive),
    ];
    folders.extend((0..LABELS).map(|n| Folder::own(format!("Label_{n}"), Role::Label)));
    folders
}

/// An account whose every message is indexed, each in one folder, as the fill leaves it.
fn indexed() -> State {
    let threads = bench::messages() * 10 / 17;
    let now = i64::try_from(now_secs()).unwrap() * 1000;
    let mut state = State::default();
    for folder in folders() {
        state.folders.insert(
            folder.name,
            Indexed {
                uid_validity: 7,
                uid_next: 1,
                oldest: 1,
                complete: true,
                keywords_read: true,
                mod_seq: Some(1),
                exists: Some(0),
                synced: Some(now_secs()),
                swept: Some(now_secs()),
                ..Default::default()
            },
        );
    }
    // The oldest first, as UIDs are given.
    for n in (0..threads).rev() {
        let row = bench::thread(n, threads, now);
        let thread = thread_id(&row.message_ids[0]);
        let home = row
            .labels
            .iter()
            .find_map(|label| match label.as_str() {
                "INBOX" => Some("INBOX"),
                label => label.starts_with("Label_").then_some(label),
            })
            .unwrap_or("Archive");
        for (m, message_id) in row.message_ids.iter().enumerate() {
            let last = m + 1 == row.message_count;
            let mut entry = entry(message_id, &thread, row.timestamp_ms, true);
            entry.from = Person {
                name: row.sender.clone(),
                address: row.senders[m].clone(),
            };
            entry.to = vec![Person {
                name: "Me Myself".into(),
                address: "me@example.com".into(),
            }];
            entry.subject = row.subject.clone();
            entry.snippet = row.snippet.clone();
            entry.dmarc_domain = Some("example.com".into());
            entry.timestamp_ms -= (row.message_count - 1 - m) as i64 * 3_600_000;
            entry.seen = !(last && row.unread);
            entry.flagged = last && row.starred;
            let sent = m > 0 && row.labels.iter().any(|label| label == "SENT");
            let folder = state
                .folders
                .get_mut(if sent { "Sent" } else { home })
                .unwrap();
            folder.messages.insert(folder.uid_next, entry.into());
            folder.uid_next += 1;
            folder.exists = Some(folder.uid_next - 1);
        }
    }
    state
}

#[test]
#[ignore = "a benchmark"]
fn bench_imap_index() {
    let store = Arc::new(Store::temp());
    let before = bench::memory_mb();
    let client = offline_client();
    *client.state.lock().unwrap() = indexed();
    *client.folders.lock().unwrap() = Some(folders());
    println!(
        "{} messages in {} folders; the index in memory takes {:.0} MB",
        bench::messages(),
        folders().len(),
        bench::memory_mb() - before
    );
    client.keep_rows_in(&store);
    timed("keep the whole index", 5, || (), || client.save());
    println!(
        "{:<52} {:>10} MB on disk",
        "",
        store.size_on_disk() / 1_000_000
    );
    timed(
        "take the index up at launch",
        5,
        || (),
        || {
            let opened = offline_client();
            opened.keep_rows_in(&store);
            assert!(!opened.state.lock().unwrap().folders.is_empty());
        },
    );
    let folders = folders();
    let inbox = &folders[0];
    // What a check does once the server said one message was read elsewhere.
    timed(
        "a check with one message changed",
        7,
        || (),
        || {
            let mut known = client.state.lock().unwrap().folders["INBOX"].clone();
            let (_, message) = known.messages.iter_mut().next_back().unwrap();
            let message = &mut *message;
            message.seen = !message.seen;
            let thread = message.thread.clone();
            let mut state = client.state.lock().unwrap();
            assert!(state.keep_folder(inbox, known, false, 0, &[]));
            state.note(&thread, Arrival::No);
            drop(state);
            client.save_due();
        },
    );
    let page = |view: View, label: Option<&str>, after: Option<(i64, &str)>, needed: usize| {
        let shown: Vec<Folder> = match view {
            View::AllMail => folders.clone(),
            View::Inbox => vec![inbox.clone()],
            _ => folders
                .iter()
                .filter(|f| Some(f.label().as_str()) == label)
                .cloned()
                .collect(),
        };
        let takes = Shown::new(view, label, &shown);
        client
            .rows(&folders, view, false, &takes, after, needed)
            .unwrap()
    };
    timed(
        "a page of the Inbox from the index",
        5,
        || (),
        || page(View::Inbox, None, None, 51),
    );
    timed(
        "a page of All Mail from the index (the fill)",
        5,
        || (),
        || page(View::AllMail, None, None, 501),
    );
    let threads: Vec<String> = page(View::Inbox, None, None, 100)
        .into_iter()
        .map(|row| row.id)
        .collect();
    let mut opened = threads.iter().cycle();
    timed(
        "find a conversation's messages in the index",
        20,
        || (),
        || {
            assert!(
                !client
                    .copies_in(&folders, opened.next().unwrap())
                    .is_empty()
            );
        },
    );
    timed(
        "the row of one changed conversation",
        10,
        || (),
        || client.summaries(&threads[..1], false).unwrap(),
    );
    timed(
        "unread counts of every folder from the index",
        5,
        || (),
        || {
            let state = client.state.lock().unwrap();
            folders
                .iter()
                .map(|folder| unread_threads(state.folders.get(&folder.name), 1))
                .sum::<u32>()
        },
    );
    println!("memory {:.0} MB", bench::memory_mb());
}
