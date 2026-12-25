//! How long the store takes with a large mailbox, for `docs/benchmarks.md`:
//! `cargo test --release -p nimbra-core --lib bench_ -- --ignored --nocapture --test-threads=1`.

use std::path::PathBuf;

use super::tests::*;
use super::*;
use crate::bench::{self, LABELS, timed};
use crate::testing::Fake;

/// The store of the benchmarks' mailbox: made once, in the system's temporary folder, and
/// used again by later runs (delete it to make it afresh).
fn large() -> (Arc<MailStore>, usize) {
    let threads = bench::messages() * 10 / 17;
    let dir = std::env::temp_dir().join(format!("nimbra-bench-{threads}"));
    let path = dir.join(FILE);
    let made = dir.join("made");
    let key = || DbKey::from_bytes([3; 32]);
    if made.exists() {
        return (Arc::new(MailStore::open_at(&path, key()).unwrap()), threads);
    }
    let _ = std::fs::remove_dir_all(&dir);
    let db = Arc::new(MailStore::open_at(&path, key()).unwrap());
    let now = now_ms();
    let mut mailboxes: Vec<(View, Option<String>)> = vec![
        (View::AllMail, None),
        (View::Inbox, None),
        (View::Starred, None),
        (View::Sent, None),
        (View::Done, None),
    ];
    // Half the labels were opened once; the others never.
    for label in (0..LABELS).step_by(2) {
        mailboxes.push((View::Label(label), Some(format!("Label_{label}"))));
    }
    db.write(move |tx| {
        set_value(tx, WINDOW, &Window::Everything)?;
        set_value(tx, HISTORY, &"1")?;
        for (view, label) in &mailboxes {
            let name = stored_name(*view, label.as_deref()).unwrap();
            insert_mailbox(tx, &name, *view, label.as_deref())?;
            set_edge(tx, &name, None, None, true, false)?;
        }
        Ok(())
    })
    .unwrap();
    let started = Instant::now();
    for from in (0..threads).step_by(2_000) {
        let to = (from + 2_000).min(threads);
        // Read and laid out on every core, written together.
        let rows: Vec<(Summary, Row)> = std::thread::scope(|scope| {
            let parts: Vec<_> = (0..4)
                .map(|part| {
                    scope.spawn(move || {
                        (from..to)
                            .filter(|n| n % 4 == part)
                            .map(|n| {
                                let summary = bench::thread(n, threads, now);
                                let mut row = Row::from_summary(summary.clone());
                                row.fill(bench::messages_of(&summary));
                                (summary, row)
                            })
                            .collect::<Vec<_>>()
                    })
                })
                .collect();
            parts.into_iter().flat_map(|p| p.join().unwrap()).collect()
        });
        db.write(move |tx| {
            let all = super::mailboxes(tx)?;
            for (summary, row) in &rows {
                let rowid = put_thread(tx, summary, None)?;
                place(tx, rowid, summary, &all)?;
                put_content(tx, &summary.id, &Content::of(row), row.html.as_deref())?;
            }
            Ok(())
        })
        .unwrap();
    }
    println!("made {threads} conversations in {:?}", started.elapsed());
    db.close();
    std::fs::write(made, b"").unwrap();
    (Arc::new(MailStore::open_at(&path, key()).unwrap()), threads)
}

/// As after ten quiet seconds (`QUIET`): nothing of the file kept in memory.
fn cold(db: &MailStore) {
    for reader in locked(&db.readers).iter() {
        reader.release_memory().unwrap();
    }
}

fn size_of(path: &Path) -> u64 {
    files_of(path)
        .iter()
        .filter_map(|file| std::fs::metadata(file).ok())
        .map(|m| m.len())
        .sum()
}

#[test]
#[ignore = "a benchmark"]
fn bench_mail_store() {
    let (db, threads) = large();
    let path: PathBuf = db.path().to_path_buf();
    println!(
        "{} messages, {threads} conversations, {} MB",
        bench::messages(),
        size_of(&path) / 1_000_000
    );
    db.close();
    timed(
        "open the store",
        7,
        || (),
        || {
            let db = MailStore::open_at(&path, DbKey::from_bytes([3; 32])).unwrap();
            db.close();
        },
    );
    let db = Arc::new(MailStore::open_at(&path, DbKey::from_bytes([3; 32])).unwrap());
    let cooled = || cold(&db);
    for (name, view, label) in [
        ("first page, Inbox", View::Inbox, None),
        ("first page, All Mail", View::AllMail, None),
        ("first page, Done", View::Done, None),
        ("first page, a label", View::Label(4), Some("Label_4")),
    ] {
        timed(name, 7, cooled, || {
            let page = db.page(view, label, None, 50).unwrap();
            assert_eq!(page.rows.len(), 50);
        });
    }
    timed("20 pages down the Inbox", 3, cooled, || {
        let mut cursor = None;
        for _ in 0..20 {
            let page = db.page(View::Inbox, None, cursor.as_deref(), 50).unwrap();
            cursor = page.cursor;
        }
    });
    let deep = db.page(View::Inbox, None, None, 400).unwrap().rows;
    let mut opened = deep.iter().cycle();
    timed("open a kept conversation", 50, cooled, || {
        db.thread_listed(opened.next().unwrap()).unwrap().unwrap()
    });
    timed("the kept mail's size (kept)", 5, cooled, || {
        db.kept().unwrap()
    });
    timed("counts", 5, cooled, || db.counts().unwrap());
    timed("the fill's progress", 5, cooled, || {
        backfill::progress(&db).unwrap()
    });
    for typed in [
        "t",
        "th",
        "the",
        "meeting",
        "invoice report",
        "bacoxen",
        "from:ba",
        "from:the invoice",
        "subject:order",
        "is:unread meeting",
        "zzzz",
    ] {
        let mut found = 0;
        let name = format!("search {typed:?}");
        timed(&name, 5, cooled, || {
            found = db.typed(typed, 50).unwrap().len();
        });
        println!("{:<52} {found:>10} found", "");
    }
    // The change feed.
    let fake = Fake::new("me@example.com");
    let now = now_ms();
    {
        let mut all = fake.threads.lock().unwrap();
        for n in 0..200 {
            all.push(bench::thread(n, threads, now));
        }
    }
    *fake.latest.lock().unwrap() = "1".into();
    timed("a check that finds nothing new", 7, cooled, || {
        sync(&*fake, &db, &[]).unwrap()
    });
    for count in [1, 200] {
        let mut turn = 0;
        timed(&format!("a check with {count} changed"), 5, cooled, || {
            turn += 1;
            {
                let mut all = fake.threads.lock().unwrap();
                for thread in all.iter_mut().take(count) {
                    thread.starred = turn % 2 == 0;
                }
            }
            let ids: Vec<String> = (0..count)
                .map(|n| bench::thread(n, threads, now).id)
                .collect();
            let ids: Vec<&str> = ids.iter().map(String::as_str).collect();
            changed(&fake, &ids);
            sync(&*fake, &db, &[]).unwrap()
        });
    }
    let picked: Vec<String> = deep.iter().filter_map(|r| r.id.clone()).take(200).collect();
    for count in [1, 200] {
        let mut read = false;
        timed(&format!("mark {count} read or unread"), 6, cooled, || {
            read = !read;
            let unread = vec!["UNREAD".to_string()];
            for id in picked.iter().take(count) {
                let (add, remove) = if read {
                    (Vec::new(), unread.clone())
                } else {
                    (unread.clone(), Vec::new())
                };
                db.relabel_soon(id, add, remove);
            }
            assert!(db.flush(Instant::now() + Duration::from_secs(60)));
        });
    }
    let mut row = db.thread(&picked[0]).unwrap().unwrap();
    row.fill(bench::messages_of(&bench::thread(0, threads, now)));
    timed("keep a conversation's messages", 10, cooled, || {
        db.keep_content(&row).unwrap()
    });
    timed(
        "open a label never opened",
        5,
        || {
            cold(&db);
            db.write(|tx| {
                tx.execute("DELETE FROM members WHERE mailbox = 'label-Label_1'", [])?;
                tx.execute("DELETE FROM mailboxes WHERE name = 'label-Label_1'", [])?;
                Ok(())
            })
            .unwrap();
        },
        || {
            let page = db.page(View::Label(1), Some("Label_1"), None, 50).unwrap();
            assert_eq!(page.rows.len(), 50);
        },
    );
    timed("find a message by its id", 5, cooled, || {
        db.find_message("<100.0@example.com>").unwrap().unwrap()
    });
    println!("memory {:.0} MB", bench::memory_mb());
    db.close();
}
