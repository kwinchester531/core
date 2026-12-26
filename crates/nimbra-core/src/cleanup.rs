//! Clean up: the people and companies who mail an inbox in bulk, sender by sender, for the
//! user to keep, unsubscribe from, mark done or delete; and the inbox's old mail, to mark
//! done. Nothing here changes mail: it reads the inbox and says what could go (`scan`).
//!
//! Only mail whose own headers say it was sent in bulk or to a list is ever listed
//! (`sorting::shape`), and never from anyone the account has written to, an address of its
//! own, or a sender with a starred conversation. A listed sender's receipts, codes, invites
//! and mail with files are kept whatever the user chooses (`protected`).

use std::collections::{HashMap, HashSet};

use anyhow::Result;
use serde::{Deserialize, Serialize};

use crate::mail::{Authenticity, Message, Provider, Summary, View};
use crate::sorting::{Knows, Shape};

/// A sender needs this many conversations in the inbox to be listed.
pub const FEWEST: usize = 2;
/// The most senders whose newest message is read (a network request each).
pub const MOST_CHECKED: usize = 300;
/// The inbox rows asked for at a time.
const PAGE: usize = 500;
/// The most inbox rows read.
const MOST_ROWS: usize = 100_000;
/// The most pages of Sent read for the people written to.
const MOST_SENT_PAGES: usize = 200;
/// Read mail older than this is old mail.
pub const OLD_READ_DAYS: i64 = 90;
/// Codes, alerts and shipping notices older than this are old mail.
pub const OLD_NOTICE_DAYS: i64 = 14;
/// Unread mail older than this is offered too, unticked.
pub const OLD_UNREAD_DAYS: i64 = 365;
const DAY_MS: i64 = 86_400_000;

/// Where a listed sender goes in the list.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Group {
    NeverRead,
    SometimesRead,
    /// Half or more read: probably wanted, folded.
    MostlyRead,
    /// Sent to a list (a project's notifications, a group): folded, and never unsubscribed
    /// from all at once, as its link may leave one conversation or a whole group.
    Notifications,
}

/// How a sender's list takes the user off.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Leave {
    /// Nimbra asks the list itself (RFC 8058, `unsubscribe::leave`).
    OneClick,
    /// An email to the list's address, from the address the mail came to.
    Mail,
    /// The list's own page, in the browser.
    Page,
    /// No way the mail offers, or the sender is forged: Delete and Block instead.
    None,
}

/// Why a sender with mail in the inbox is not listed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Skipped {
    /// One of the account's own addresses.
    Me,
    /// The account has written to them.
    WroteTo,
    /// One of their conversations is starred.
    Starred,
    /// Their newest message reads as written by someone, or sent by a system to the account
    /// alone (a receipt, an alert): not bulk.
    NotBulk,
    /// Fewer than `FEWEST` conversations.
    Few,
    /// Bulk, but every conversation of theirs is kept (receipts and the like).
    AllKept,
    /// Their newest message could not be read, or more than `MOST_CHECKED` were.
    Unchecked,
}

/// One sender as the list shows it: an address, or a company's several addresses under one
/// name (`key`).
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Sender {
    pub name: String,
    pub addresses: Vec<String>,
    /// Their inbox conversations.
    pub count: usize,
    /// Of those, the ones read.
    pub read: usize,
    pub newest_ms: i64,
    pub oldest_ms: i64,
    /// Conversations in the last 8 weeks, for "~4 a week".
    pub recent: usize,
    /// The newest subjects, newest first, with their times.
    pub subjects: Vec<(String, i64)>,
    /// Conversations kept whatever is chosen: receipts and the like, files, invites, mail
    /// from an address of theirs that is not bulk.
    pub protected: usize,
    /// The conversations Delete or Mark as done would move.
    pub threads: Vec<String>,
    pub group: Option<Group>,
    pub leave: Leave,
    /// Their newest message failed its domain's check (DMARC): it may not be them.
    pub forged: bool,
    pub skipped: Option<Skipped>,
    /// What their newest message's headers said, address by address, for the report.
    pub shapes: Vec<(String, Option<Shape>)>,
}

impl Sender {
    pub fn listed(&self) -> bool {
        self.group.is_some()
    }
}

/// What a scan found.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Report {
    /// Conversations in the inbox.
    pub inbox: usize,
    /// Every sender, listed or not, most mail first.
    pub senders: Vec<Sender>,
    /// People the account's Sent mail was written to.
    pub written_to: usize,
    /// Old mail to mark done: read and older than `OLD_READ_DAYS`, and codes, alerts and
    /// notices older than `OLD_NOTICE_DAYS` (each once), outside listed senders' mail.
    pub old_read: usize,
    pub old_notices: usize,
    pub old_total: usize,
    /// Unread and older than `OLD_UNREAD_DAYS`: offered, never ticked.
    pub old_unread: usize,
    /// Whether the inbox had more rows than were read.
    pub cut_short: bool,
}

impl Report {
    /// The inbox conversations that listed senders the user probably wants gone (never or
    /// sometimes read) and old mail would take out of the inbox.
    pub fn clearable(&self) -> usize {
        let senders: usize = self
            .senders
            .iter()
            .filter(|s| matches!(s.group, Some(Group::NeverRead | Group::SometimesRead)))
            .map(|s| s.threads.len())
            .sum();
        senders + self.old_total
    }
}

/// The key a sender is grouped by: a company's name and organisational domain, so its
/// news@ and deals@ (or mail.x.com and email.x.com) are one sender; else the address. Never
/// by domain alone, and never for a mail provider for everyone (`avatars::is_personal`),
/// whose addresses are each someone else.
pub fn key(name: &str, address: &str) -> String {
    let address = address.trim().to_lowercase();
    let name = name.trim().to_lowercase();
    let organisation = address
        .rsplit_once('@')
        .filter(|(_, domain)| !crate::avatars::is_personal(domain))
        .and_then(|(_, domain)| crate::mail::organisation(domain));
    match organisation {
        Some(organisation) if !name.is_empty() && name != address => {
            format!("{name}\u{0}{organisation}")
        }
        _ => address,
    }
}

/// Whether a conversation is kept whatever is chosen for its sender: about something of the
/// account's own (an order, a payment, a code: `sorting::about_own`), with a file or an
/// invite, or a conversation: someone else wrote in it too, or the account did.
pub fn protected(row: &Summary) -> bool {
    let mut senders = row
        .senders
        .iter()
        .map(|s| s.trim())
        .filter(|s| !s.is_empty());
    let first = senders.next();
    crate::sorting::about_own(&row.subject)
        || row.has_attachments == Some(true)
        || row.has_invite == Some(true)
        || senders.any(|s| Some(s) != first)
        || row.message_labels.iter().flatten().any(|l| l == "SENT")
}

/// The senders of `rows` (the inbox), grouped by `key`, with what can be told without
/// reading any message: `Me`, `WroteTo` (`knows`, and `written`, the people Sent was written
/// to), `Starred`, `Few`. Most mail first.
pub fn senders(
    rows: &[Summary],
    knows: &impl Knows,
    written: &HashSet<String>,
    now_ms: i64,
) -> Vec<Sender> {
    let mut by_key: HashMap<String, Sender> = HashMap::new();
    let mut starred: HashSet<String> = HashSet::new();
    for row in rows {
        let address = row.sender_address.trim().to_lowercase();
        if address.is_empty() {
            continue;
        }
        let at = row.received_ms.unwrap_or(row.timestamp_ms);
        let key = key(&row.sender, &address);
        if row.starred {
            starred.insert(key.clone());
        }
        let sender = by_key.entry(key).or_insert_with(|| Sender {
            name: row.sender.trim().to_string(),
            addresses: Vec::new(),
            count: 0,
            read: 0,
            newest_ms: i64::MIN,
            oldest_ms: i64::MAX,
            recent: 0,
            subjects: Vec::new(),
            protected: 0,
            threads: Vec::new(),
            group: None,
            leave: Leave::None,
            forged: false,
            skipped: None,
            shapes: Vec::new(),
        });
        if !sender.addresses.contains(&address) {
            sender.addresses.push(address);
        }
        sender.count += 1;
        sender.read += usize::from(!row.unread);
        sender.newest_ms = sender.newest_ms.max(at);
        sender.oldest_ms = sender.oldest_ms.min(at);
        sender.recent += usize::from(now_ms - at <= 56 * DAY_MS);
        sender.subjects.push((row.subject.clone(), at));
    }
    let mut senders: Vec<Sender> = by_key
        .into_iter()
        .map(|(key, mut sender)| {
            sender.subjects.sort_by_key(|s| std::cmp::Reverse(s.1));
            sender.subjects.truncate(3);
            let any = |f: &dyn Fn(&str) -> bool| sender.addresses.iter().any(|a| f(a));
            sender.skipped = if any(&|a| knows.is_me(a)) {
                Some(Skipped::Me)
            } else if any(&|a| written.contains(a) || knows.wrote_to(a)) {
                Some(Skipped::WroteTo)
            } else if starred.contains(&key) {
                Some(Skipped::Starred)
            } else if sender.count < FEWEST {
                Some(Skipped::Few)
            } else {
                None
            };
            sender
        })
        .collect();
    senders.sort_by(|a, b| b.count.cmp(&a.count).then(a.name.cmp(&b.name)));
    senders
}

/// Lists `sender` or skips it, by the newest message of each of its addresses (`newest`:
/// `None` where it could not be read), and picks the conversations its choice would move
/// out of `rows`. Only addresses whose newest message is bulk or to a list count; the rest
/// of the sender's mail is kept (`protected`).
pub fn judge(sender: &mut Sender, newest: &[(String, Option<&Message>)], rows: &[Summary]) {
    if sender.skipped.is_some() {
        return;
    }
    sender.shapes = newest
        .iter()
        .map(|(address, message)| (address.clone(), message.and_then(|m| m.shape)))
        .collect();
    let bulk: Vec<(&String, &Message)> = newest
        .iter()
        .filter_map(|(address, message)| message.map(|m| (address, m)))
        .filter(|(_, m)| bulk_by_headers(m))
        .collect();
    if bulk.is_empty() {
        sender.skipped = Some(if newest.iter().all(|(_, m)| m.is_none()) {
            Skipped::Unchecked
        } else {
            Skipped::NotBulk
        });
        return;
    }
    let bulk_addresses: HashSet<&str> = bulk.iter().map(|(a, _)| a.as_str()).collect();
    // Read is told by the mail that would go: reading a shop's receipts is no reading of
    // its offers.
    let mut read = 0;
    for row in rows {
        let address = row.sender_address.trim().to_lowercase();
        if !sender.addresses.contains(&address) {
            continue;
        }
        if bulk_addresses.contains(address.as_str()) && !protected(row) {
            sender.threads.push(row.id.clone());
            read += usize::from(!row.unread);
        } else {
            sender.protected += 1;
        }
    }
    if sender.threads.is_empty() {
        sender.skipped = Some(Skipped::AllKept);
        return;
    }
    let newest_bulk = bulk
        .iter()
        .max_by_key(|(_, m)| m.timestamp_ms)
        .map(|(_, m)| *m)
        .expect("not empty");
    sender.forged = newest_bulk.authenticity == Authenticity::Fail;
    sender.leave = if sender.forged {
        Leave::None
    } else if newest_bulk.one_click {
        Leave::OneClick
    } else {
        match newest_bulk.unsubscribe.as_deref() {
            Some(link) if link.to_ascii_lowercase().starts_with("mailto:") => Leave::Mail,
            Some(_) => Leave::Page,
            None => Leave::None,
        }
    };
    let listed_only = bulk.iter().all(|(_, m)| m.shape == Some(Shape::Listed));
    sender.group = Some(if listed_only {
        Group::Notifications
    } else if read == 0 {
        Group::NeverRead
    } else if read * 2 >= sender.threads.len() {
        Group::MostlyRead
    } else {
        Group::SometimesRead
    });
}

/// Mail sent in bulk or to a list, by its headers. A provider that reads no headers
/// (`shape` `None`) falls back on one-click unsubscribing, which bulk senders must offer.
fn bulk_by_headers(message: &Message) -> bool {
    match message.shape {
        Some(shape) => matches!(shape, Shape::Bulk | Shape::Listed),
        None => message.one_click,
    }
}

/// Counts the inbox's old mail (`Report::old_*`), leaving out the conversations listed
/// senders' choices would move (`taken`) and starred ones.
fn old_mail(report: &mut Report, rows: &[Summary], taken: &HashSet<&str>, now_ms: i64) {
    for row in rows {
        if row.starred || taken.contains(row.id.as_str()) {
            continue;
        }
        let age = now_ms - row.received_ms.unwrap_or(row.timestamp_ms);
        let read_old = !row.unread && age > OLD_READ_DAYS * DAY_MS;
        let notice_old = crate::sorting::about_own(&row.subject) && age > OLD_NOTICE_DAYS * DAY_MS;
        report.old_read += usize::from(read_old);
        report.old_notices += usize::from(notice_old);
        report.old_total += usize::from(read_old || notice_old);
        report.old_unread += usize::from(row.unread && age > OLD_UNREAD_DAYS * DAY_MS);
    }
}

/// What a scan is doing, for a progress line.
#[derive(Clone, Copy, Debug)]
pub enum Step {
    /// Inbox conversations read so far.
    Inbox(usize),
    /// Sent pages read so far.
    Sent(usize),
    /// Senders checked, of how many.
    Checking(usize, usize),
}

/// Reads the inbox and Sent of `client`'s account and says what Clean up would list.
/// Changes nothing. Blocking (network): the inbox's rows a page at a time, Sent's people,
/// then one conversation for each address of the first `MOST_CHECKED` senders.
pub fn scan(
    client: &dyn Provider,
    knows: &impl Knows,
    now_ms: i64,
    progress: &dyn Fn(Step),
) -> Result<Report> {
    let mut rows: Vec<Summary> = Vec::new();
    let mut page: Option<String> = None;
    let mut cut_short = false;
    loop {
        let (more, next) = client.threads_page(View::Inbox, None, PAGE, page.as_deref())?;
        rows.extend(more);
        progress(Step::Inbox(rows.len()));
        match next {
            Some(next) if rows.len() < MOST_ROWS => page = Some(next),
            Some(_) => {
                cut_short = true;
                break;
            }
            None => break,
        }
    }
    let mut written: HashSet<String> = HashSet::new();
    let mut page: Option<String> = None;
    for n in 1..=MOST_SENT_PAGES {
        let (met, next) = client.people_page(true, page.as_deref())?;
        for m in met.iter().filter(|m| m.sent) {
            for person in m.to.iter().chain(&m.cc) {
                written.insert(person.address.trim().to_lowercase());
            }
        }
        progress(Step::Sent(n));
        match next {
            Some(next) => page = Some(next),
            None => break,
        }
    }
    let mut senders = senders(&rows, knows, &written, now_ms);
    let to_check: Vec<usize> = senders
        .iter()
        .enumerate()
        .filter(|(_, s)| s.skipped.is_none())
        .map(|(i, _)| i)
        .collect();
    let total = to_check.len().min(MOST_CHECKED);
    for (done, &i) in to_check.iter().enumerate() {
        if done >= MOST_CHECKED {
            senders[i].skipped = Some(Skipped::Unchecked);
            continue;
        }
        progress(Step::Checking(done + 1, total));
        let addresses = senders[i].addresses.clone();
        let messages: Vec<(String, Option<Message>)> = addresses
            .into_iter()
            .map(|address| {
                let message = newest_from(client, &rows, &address);
                (address, message)
            })
            .collect();
        let newest: Vec<(String, Option<&Message>)> = messages
            .iter()
            .map(|(a, m)| (a.clone(), m.as_ref()))
            .collect();
        judge(&mut senders[i], &newest, &rows);
    }
    let taken: HashSet<&str> = senders
        .iter()
        .filter(|s| matches!(s.group, Some(Group::NeverRead | Group::SometimesRead)))
        .flat_map(|s| s.threads.iter().map(String::as_str))
        .collect();
    let mut report = Report {
        inbox: rows.len(),
        written_to: written.len(),
        cut_short,
        ..Report::default()
    };
    old_mail(&mut report, &rows, &taken, now_ms);
    report.senders = senders;
    Ok(report)
}

/// The newest message from `address` in its newest inbox conversation of `rows`, read from
/// the server. `None` when it could not be read.
fn newest_from(client: &dyn Provider, rows: &[Summary], address: &str) -> Option<Message> {
    let row = rows
        .iter()
        .filter(|r| r.sender_address.trim().eq_ignore_ascii_case(address))
        .max_by_key(|r| r.received_ms.unwrap_or(r.timestamp_ms))?;
    let messages = client.thread(&row.id).ok()?;
    messages
        .into_iter()
        .filter(|m| m.address.trim().eq_ignore_ascii_case(address))
        .max_by_key(|m| m.timestamp_ms)
}

#[cfg(test)]
mod tests;
