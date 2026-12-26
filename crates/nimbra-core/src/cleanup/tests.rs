use std::collections::HashSet;

use super::*;
use crate::mail::Person;
use crate::sorting::Category;
use crate::testing::Fake;

const DAY: i64 = DAY_MS;
const NOW: i64 = 1_000 * DAY;

struct Knew {
    me: &'static str,
    wrote: &'static [&'static str],
}

impl Knows for Knew {
    fn is_me(&self, address: &str) -> bool {
        address.eq_ignore_ascii_case(self.me)
    }
    fn wrote_to(&self, address: &str) -> bool {
        self.wrote.iter().any(|a| a.eq_ignore_ascii_case(address))
    }
    fn chosen(&self, _: &str) -> Option<Category> {
        None
    }
}

const KNEW: Knew = Knew {
    me: "me@example.com",
    wrote: &["friend@example.org"],
};

/// An inbox conversation from `name <address>`, `days` old.
fn row(id: &str, name: &str, address: &str, subject: &str, days: i64, unread: bool) -> Summary {
    let labels: &[&str] = if unread {
        &["INBOX", "UNREAD"]
    } else {
        &["INBOX"]
    };
    let mut row = Fake::thread(id, labels, NOW - days * DAY);
    row.sender = name.into();
    row.sender_address = address.into();
    row.senders = vec![name.into()];
    row.subject = subject.into();
    row
}

fn message(
    address: &str,
    shape: Option<Shape>,
    unsubscribe: Option<&str>,
    one_click: bool,
) -> Message {
    Message {
        key: String::new(),
        from: Person {
            name: String::new(),
            address: address.into(),
        },
        to: Vec::new(),
        cc: Vec::new(),
        bcc: Vec::new(),
        reply_to: None,
        attachments: Vec::new(),
        unsubscribe: unsubscribe.map(str::to_string),
        one_click,
        address: address.into(),
        message_id: String::new(),
        references: Vec::new(),
        others: Vec::new(),
        sender: String::new(),
        snippet: String::new(),
        timestamp_ms: NOW,
        blocks: Vec::new(),
        html: None,
        authenticity: Authenticity::Pass,
        own_copy: false,
        draft: false,
        unread: true,
        bin: None,
        delivered_to: Vec::new(),
        security: Default::default(),
        protected_subject: None,
        shape,
    }
}

fn find<'a>(senders: &'a [Sender], name: &str) -> &'a Sender {
    senders.iter().find(|s| s.name == name).unwrap()
}

#[test]
fn a_companys_addresses_are_one_sender_but_people_on_a_mail_provider_are_not() {
    assert_eq!(
        key("Bramble", "news@mail.bramble-outdoor.com"),
        key("Bramble", "deals@email.bramble-outdoor.com")
    );
    assert_ne!(
        key("Bramble", "news@bramble-outdoor.com"),
        key("Other", "news@bramble-outdoor.com")
    );
    // Two people called Sam on Gmail are two senders.
    assert_ne!(key("Sam", "sam.a@gmail.com"), key("Sam", "sam.b@gmail.com"));
    // A name that is only the address says nothing.
    assert_eq!(key("x@shop.example", "x@shop.example"), "x@shop.example");
}

#[test]
fn people_written_to_starred_senders_and_one_offs_are_never_listed() {
    let mut starred = row("s1", "Starry", "hi@starry.example", "Hi", 3, false);
    starred.starred = true;
    let rows = vec![
        row("f1", "Friend", "friend@example.org", "News", 1, true),
        row("f2", "Friend", "friend@example.org", "News", 2, true),
        row("w1", "Club", "club@lists.example", "Meeting", 1, true),
        row("w2", "Club", "club@lists.example", "Meeting", 9, true),
        starred,
        row("s2", "Starry", "hi@starry.example", "Hi", 4, true),
        row("o1", "Once", "once@shop.example", "Hello", 1, true),
        row("m1", "Me", "me@example.com", "Note to self", 1, true),
        row("m2", "Me", "me@example.com", "Note to self", 2, true),
    ];
    let written: HashSet<String> = ["club@lists.example".to_string()].into();
    let senders = senders(&rows, &KNEW, &written, NOW);
    assert_eq!(find(&senders, "Friend").skipped, Some(Skipped::WroteTo));
    // Known only from Sent, not from the contacts book (a new account's).
    assert_eq!(find(&senders, "Club").skipped, Some(Skipped::WroteTo));
    assert_eq!(find(&senders, "Starry").skipped, Some(Skipped::Starred));
    assert_eq!(find(&senders, "Once").skipped, Some(Skipped::Few));
    assert_eq!(find(&senders, "Me").skipped, Some(Skipped::Me));
}

#[test]
fn a_shop_is_listed_for_its_offers_and_keeps_its_receipts() {
    let mut invoice = row(
        "b4",
        "Bramble",
        "news@bramble-outdoor.com",
        "March statement",
        3,
        false,
    );
    invoice.has_attachments = Some(true);
    let rows = vec![
        row(
            "b1",
            "Bramble",
            "news@bramble-outdoor.com",
            "40% off everything",
            1,
            true,
        ),
        row(
            "b2",
            "Bramble",
            "news@bramble-outdoor.com",
            "New arrivals",
            2,
            true,
        ),
        row(
            "b3",
            "Bramble",
            "news@bramble-outdoor.com",
            "Your order has shipped",
            3,
            false,
        ),
        invoice,
        // Its receipts come from another address, whose newest message is a system's.
        row(
            "b5",
            "Bramble",
            "orders@bramble-outdoor.com",
            "Thanks for shopping",
            4,
            false,
        ),
    ];
    let mut senders = senders(&rows, &KNEW, &HashSet::new(), NOW);
    let bramble = &mut senders[0];
    assert_eq!(bramble.addresses.len(), 2);
    let news = message(
        "news@bramble-outdoor.com",
        Some(Shape::Bulk),
        Some("https://bramble-outdoor.com/u"),
        true,
    );
    let orders = message(
        "orders@bramble-outdoor.com",
        Some(Shape::Automated),
        None,
        false,
    );
    judge(
        bramble,
        &[
            ("news@bramble-outdoor.com".into(), Some(&news)),
            ("orders@bramble-outdoor.com".into(), Some(&orders)),
        ],
        &rows,
    );
    // Read receipts are no reading of its offers.
    assert_eq!(bramble.group, Some(Group::NeverRead));
    assert_eq!(bramble.leave, Leave::OneClick);
    assert_eq!(bramble.threads, ["b1", "b2"]);
    // Shipped (by its subject), the statement (a file) and the other address's mail.
    assert_eq!(bramble.protected, 3);
}

#[test]
fn a_bulk_sender_whose_mail_is_all_kept_is_not_listed() {
    let rows = vec![
        row(
            "o1",
            "Bank",
            "alerts@bank-example.com",
            "Your statement is ready",
            1,
            true,
        ),
        row(
            "o2",
            "Bank",
            "alerts@bank-example.com",
            "Payment received",
            2,
            true,
        ),
    ];
    let mut senders = senders(&rows, &KNEW, &HashSet::new(), NOW);
    let m = message("alerts@bank-example.com", Some(Shape::Bulk), None, true);
    judge(
        &mut senders[0],
        &[("alerts@bank-example.com".into(), Some(&m))],
        &rows,
    );
    assert_eq!(senders[0].skipped, Some(Skipped::AllKept));
}

#[test]
fn mail_from_a_person_or_a_system_is_not_listed() {
    let rows = vec![
        row("p1", "Pat", "pat@work.example", "Lunch?", 1, true),
        row("p2", "Pat", "pat@work.example", "Notes", 2, true),
    ];
    let mut senders = senders(&rows, &KNEW, &HashSet::new(), NOW);
    let plain = message("pat@work.example", Some(Shape::Plain), None, false);
    judge(
        &mut senders[0],
        &[("pat@work.example".into(), Some(&plain))],
        &rows,
    );
    assert_eq!(senders[0].skipped, Some(Skipped::NotBulk));
    assert!(!senders[0].listed());
    // An unsubscribe link alone is no newsletter (receipts carry one too).
    let mut senders = super::senders(&rows, &KNEW, &HashSet::new(), NOW);
    let receipt = message(
        "pat@work.example",
        Some(Shape::Automated),
        Some("https://work.example/u"),
        false,
    );
    judge(
        &mut senders[0],
        &[("pat@work.example".into(), Some(&receipt))],
        &rows,
    );
    assert_eq!(senders[0].skipped, Some(Skipped::NotBulk));
}

#[test]
fn list_mail_is_a_notification_and_forged_senders_get_no_unsubscribe() {
    let rows = vec![
        row(
            "g1",
            "Repo",
            "notifications@code.example",
            "[repo] Issue opened",
            1,
            true,
        ),
        row(
            "g2",
            "Repo",
            "notifications@code.example",
            "[repo] PR merged",
            2,
            false,
        ),
        row(
            "x1",
            "Shopify",
            "support@verify-shop.example",
            "Verify your store",
            1,
            true,
        ),
        row(
            "x2",
            "Shopify",
            "support@verify-shop.example",
            "Final notice",
            2,
            true,
        ),
    ];
    let mut senders = senders(&rows, &KNEW, &HashSet::new(), NOW);
    let listed = message(
        "notifications@code.example",
        Some(Shape::Listed),
        Some("https://code.example/unsub/thread-1"),
        false,
    );
    let mut forged = message(
        "support@verify-shop.example",
        Some(Shape::Bulk),
        Some("https://verify-shop.example/u"),
        true,
    );
    forged.authenticity = Authenticity::Fail;
    for sender in senders.iter_mut() {
        let m = if sender.name == "Repo" {
            &listed
        } else {
            &forged
        };
        judge(sender, &[(sender.addresses[0].clone(), Some(m))], &rows);
    }
    let repo = find(&senders, "Repo");
    assert_eq!(repo.group, Some(Group::Notifications));
    let fake = find(&senders, "Shopify");
    assert!(fake.forged);
    assert_eq!(fake.leave, Leave::None);
    assert_eq!(fake.group, Some(Group::NeverRead));
}

#[test]
fn a_newsletter_thread_is_not_a_conversation_but_a_reply_is() {
    let mut digest = row(
        "d1",
        "Digest",
        "news@digest.example",
        "Daily digest",
        1,
        true,
    );
    digest.message_count = 5;
    digest.senders = vec!["Digest".into(); 5];
    assert!(!protected(&digest));
    let mut replied = digest.clone();
    replied.message_labels.push(vec!["SENT".into()]);
    assert!(protected(&replied));
    let mut someone = digest.clone();
    someone.senders.push("Ana".into());
    assert!(protected(&someone));
}

#[test]
fn old_mail_leaves_out_starred_and_listed_senders_and_counts_each_once() {
    let mut starred = row("s", "A", "a@x.example", "Old but starred", 200, false);
    starred.starred = true;
    let rows = vec![
        row("r", "A", "a@x.example", "Old and read", 200, false),
        row("c", "B", "b@y.example", "Your verification code", 20, true),
        row(
            "both",
            "B",
            "b@y.example",
            "Your order has shipped",
            200,
            false,
        ),
        row("u", "C", "c@z.example", "Old unread", 400, true),
        row("new", "C", "c@z.example", "Recent", 3, false),
        row("taken", "D", "d@w.example", "Old offer", 300, false),
        starred,
    ];
    let mut report = Report::default();
    old_mail(&mut report, &rows, &["taken"].into(), NOW);
    assert_eq!(report.old_read, 2);
    assert_eq!(report.old_notices, 2);
    assert_eq!(report.old_total, 3);
    assert_eq!(report.old_unread, 1);
}

#[test]
fn shape_is_read_from_a_messages_headers() {
    let raw = b"From: Shop <news@shop.example>\r\nTo: me@example.com\r\nSubject: Sale\r\n\
List-Unsubscribe: <https://shop.example/u>\r\nList-Unsubscribe-Post: List-Unsubscribe=One-Click\r\n\
Content-Type: text/plain\r\n\r\nHi";
    let receiver = crate::mail::Receiver::Imap("imap.example.net".into());
    let m = crate::mime::message(raw, "k", &receiver, &crate::smime::Keys::none()).unwrap();
    assert_eq!(m.shape, Some(Shape::Bulk));
}
