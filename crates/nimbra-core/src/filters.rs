//! Filters: what to do with new mail that matches a search, as Gmail's filters do, on
//! every kind of account. Each account keeps its own, in its store on this device.
//!
//! - A filter is a search (`query::Query`: the words the search field takes) and what to
//!   do: skip the inbox, mark read, star, add labels, move to one folder, or Trash.
//! - Only new mail is filtered: a message that reaches the inbox, from someone else, after
//!   the filter was made. Each message once (`Kept::handled`), so a conversation the user
//!   puts back in the inbox stays there. `screen` filters mail as it arrives (with the
//!   blocked senders' screen, which runs first); `sweep` catches up once a session on what
//!   arrived while Nimbra was closed.
//! - It judges the newly arrived message alone, as Gmail does, not the older ones of its
//!   conversation; what is done is done to the conversation, as the app's every action is.
//! - Every filter that matches applies. Trash wins over the rest. A label is added by each
//!   filter that adds one; a message moves to one folder only, the first matching filter's
//!   (an account that keeps mail in folders has a message in one).
//! - A filter whose label or folder is gone (deleted or renamed) skips only that: nothing
//!   is made for it, and a move that cannot happen leaves the mail in the inbox.
//! - Nothing is asked of the server while an account has no filters. With some, what the
//!   list of new mail already says (sender, subject, preview) settles most; only a filter
//!   it cannot settle (words that may be in the text, recipients) reads that one message.

use crate::listing;
use crate::mail::{self, Change, Message, Summary};
use crate::query::{self, Flag, Place, Query, What};
use crate::store::Store;
use anyhow::{Result, bail};
use chrono::NaiveDate;
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;

/// The most filters an account keeps.
pub const MAX: usize = 200;
/// How many messages filtered are remembered (`Kept::handled`): far more than a session's
/// new mail, so none is filtered twice.
const HANDLED: usize = 2000;
/// How many of the inbox's newest threads a sweep looks through.
const SWEEP_PAGE: usize = 100;
/// The most messages a sweep or a screen reads whole, for filters the list cannot settle.
const READ_AT_MOST: usize = 50;

const KEY: &str = "filters";
/// How far a message's date and this computer's clock may differ (ms).
const CLOCKS_MS: i64 = 10 * 60 * 1000;

/// One filter.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Filter {
    /// Its own id, to edit or delete it by.
    pub id: String,
    /// The search it matches, as typed (`Query::parse`).
    pub query: String,
    /// Skip the inbox (archive it).
    #[serde(default)]
    pub archive: bool,
    #[serde(default)]
    pub read: bool,
    #[serde(default)]
    pub star: bool,
    /// Labels to add (their ids), where a message can have several (Gmail, JMAP). Read
    /// from a single `label` too, as the first filters were kept.
    #[serde(default, alias = "label", deserialize_with = "one_or_more")]
    pub labels: Vec<String>,
    /// A folder to move to (its id), where a message is in one (IMAP). Out of the inbox.
    #[serde(default, rename = "move")]
    pub move_to: Option<String>,
    #[serde(default)]
    pub trash: bool,
    /// When it was made (ms since the epoch): mail that came before is left as it is.
    #[serde(default)]
    pub made_ms: i64,
}

impl Filter {
    /// Whether it does anything.
    pub fn acts(&self) -> bool {
        self.archive
            || self.read
            || self.star
            || !self.labels.is_empty()
            || self.move_to.is_some()
            || self.trash
    }

    /// Its search, read. An error when it is no search or matches what anything does
    /// (only words to leave out: every message would match).
    pub fn search(&self) -> Result<Query> {
        let query = Query::parse(&self.query)?;
        if query.is_empty() || query.groups.iter().all(|g| g.0.iter().all(|t| t.not)) {
            bail!("Add something mail must have to match.");
        }
        Ok(query)
    }

    /// Whether it applies to a message dated `since` (`None`: one that just arrived,
    /// whatever its date says, which a sender's clock may have wrong). A sweep's mail
    /// from before the filter was made is left as it was; a few minutes either way are
    /// the clocks'.
    fn applies_since(&self, since: Option<i64>) -> bool {
        since.is_none_or(|at| at + CLOCKS_MS >= self.made_ms)
    }

    /// The labels and folders it names (to tell when one is gone).
    pub fn places(&self) -> impl Iterator<Item = &str> {
        self.labels.iter().chain(&self.move_to).map(String::as_str)
    }
}

/// A label list, or one label alone (`null` for none).
fn one_or_more<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Vec<String>, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Labels {
        One(String),
        More(Vec<String>),
    }
    Ok(match Option::<Labels>::deserialize(d)? {
        Some(Labels::One(label)) => vec![label],
        Some(Labels::More(labels)) => labels,
        None => Vec::new(),
    })
}

/// An account's filters and what was filtered already.
#[derive(Default, Serialize, Deserialize)]
pub struct Kept {
    #[serde(default)]
    pub filters: Vec<Filter>,
    /// The messages filtered (or judged and left), newest last, at most `HANDLED`.
    #[serde(default)]
    handled: VecDeque<String>,
    /// The newest received time a sweep looked at (ms): the next looks only past it.
    #[serde(default)]
    swept_ms: i64,
}

/// The account's filters, in order. Blocking (disk).
pub fn list(store: &Store) -> Vec<Filter> {
    load(store).filters
}

fn load(store: &Store) -> Kept {
    store.load(KEY).unwrap_or_default()
}

/// Saves a filter: replaces the one with its id, or adds it at the end (made now, with a
/// new id, when it has none). Refused when it matches nothing sure or does nothing.
/// Gives back the filter as saved. Blocking (disk).
pub fn save(store: &Store, mut filter: Filter) -> Result<Filter> {
    filter.query = filter
        .query
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    filter.search()?;
    if !filter.acts() {
        bail!("Choose something for the filter to do.");
    }
    if filter.trash {
        // Trash takes it everywhere else out.
        filter.archive = false;
        filter.move_to = None;
    }
    if filter.move_to.is_some() {
        filter.archive = false;
    }
    let mut saved = filter.clone();
    let mut full = false;
    store.update(KEY, |kept: &mut Kept| {
        if let Some(old) = kept
            .filters
            .iter_mut()
            .find(|f| !saved.id.is_empty() && f.id == saved.id)
        {
            saved.made_ms = old.made_ms;
            *old = saved.clone();
            return;
        }
        if kept.filters.len() >= MAX {
            full = true;
            return;
        }
        let now = chrono::Utc::now().timestamp_millis();
        saved.made_ms = now;
        saved.id = new_id(now, &kept.filters);
        kept.filters.push(saved.clone());
    })?;
    if full {
        bail!("An account keeps at most {MAX} filters.");
    }
    Ok(saved)
}

fn new_id(now: i64, filters: &[Filter]) -> String {
    let mut n = now;
    loop {
        let id = format!("f{n:x}");
        if !filters.iter().any(|f| f.id == id) {
            return id;
        }
        n += 1;
    }
}

/// Deletes a filter. Blocking (disk).
pub fn delete(store: &Store, id: &str) -> Result<()> {
    store.update(KEY, |kept: &mut Kept| kept.filters.retain(|f| f.id != id))?;
    Ok(())
}

/// Moves a filter to `to` in the list (which decides the folder a message moves to when
/// two would move it). Blocking (disk).
pub fn reorder(store: &Store, id: &str, to: usize) -> Result<()> {
    store.update(KEY, |kept: &mut Kept| {
        if let Some(at) = kept.filters.iter().position(|f| f.id == id) {
            let filter = kept.filters.remove(at);
            let to = to.min(kept.filters.len());
            kept.filters.insert(to, filter);
        }
    })?;
    Ok(())
}

/// What the filters that matched one message add up to.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Plan {
    pub trash: bool,
    pub archive: bool,
    pub read: bool,
    pub star: bool,
    pub labels: Vec<String>,
    pub folder: Option<String>,
}

impl Plan {
    /// The filters `matched` (in list order) add up to. `known`: the account's label and
    /// folder ids as last listed (`None`: not known, so each is taken to be there); a
    /// filter's label or folder not among them is skipped.
    pub fn of<'a>(matched: impl IntoIterator<Item = &'a Filter>, known: Option<&[String]>) -> Plan {
        let there = |id: &String| known.is_none_or(|known| known.contains(id));
        let mut plan = Plan::default();
        for filter in matched {
            plan.trash |= filter.trash;
            plan.archive |= filter.archive;
            plan.read |= filter.read;
            plan.star |= filter.star;
            for label in filter.labels.iter().filter(|l| there(l)) {
                if !plan.labels.contains(label) {
                    plan.labels.push(label.clone());
                }
            }
            if plan.folder.is_none() {
                plan.folder = filter.move_to.clone().filter(there);
            }
        }
        plan
    }

    /// Whether it does nothing.
    pub fn is_empty(&self) -> bool {
        *self == Plan::default()
    }

    /// Whether the mail it is done to is still new mail worth telling about: left in the
    /// inbox and unread.
    pub fn notifies(&self) -> bool {
        !(self.trash || self.archive || self.read || self.folder.is_some())
    }

    /// Does it to a conversation. Blocking (network: a change or two).
    pub fn apply(&self, client: &mail::Client, thread: &str) -> Result<()> {
        if self.trash {
            return client.change(thread, Change::Trash);
        }
        // Before a move: over IMAP a move gives the message another key.
        if self.star {
            client.change(thread, Change::Star)?;
        }
        let mut add: Vec<&str> = self.labels.iter().map(String::as_str).collect();
        add.extend(self.folder.as_deref());
        if add.is_empty() {
            if self.read {
                client.change(thread, Change::MarkRead)?;
            }
            if self.archive {
                client.change(thread, Change::Archive)?;
            }
            return Ok(());
        }
        let mut remove = Vec::new();
        if self.archive || self.folder.is_some() {
            remove.push("INBOX");
        }
        if self.read {
            remove.push("UNREAD");
        }
        client.relabel(thread, &add, &remove)
    }
}

/// What is known of one message to judge it by: all of it (`Probe::message`), or what a
/// list row says of the latest (`Probe::row`), where the rest is unknown (`None`).
struct Probe {
    /// Its sender's name and address.
    from: (String, String),
    to: Option<Vec<(String, String)>>,
    cc: Option<Vec<(String, String)>>,
    subject: String,
    /// Its words, lowercased: all of them (`whole`), or only some.
    text: String,
    whole: bool,
    attached: Option<bool>,
    files: Option<Vec<String>>,
    labels: Vec<String>,
    unread: bool,
    starred: bool,
    day: Option<NaiveDate>,
}

fn pair(person: &mail::Person) -> (String, String) {
    (person.name.clone(), person.address.clone())
}

impl Probe {
    /// From a conversation's row, of its latest message.
    fn row(thread: &Summary) -> Probe {
        Probe {
            from: (thread.sender.clone(), thread.sender_address.clone()),
            to: None,
            cc: None,
            subject: thread.subject.clone(),
            text: format!(
                "{} {} {} {}",
                thread.sender, thread.sender_address, thread.subject, thread.snippet
            )
            .to_lowercase(),
            whole: false,
            // A conversation without files has none in its latest message; one with some
            // may have them in an older one.
            attached: (thread.has_attachments == Some(false) && thread.has_invite != Some(true))
                .then_some(false),
            files: None,
            labels: thread.labels.clone(),
            unread: thread.unread,
            starred: thread.starred,
            day: day_of(thread.received_ms.unwrap_or(thread.timestamp_ms)),
        }
    }

    /// From the message itself (`subject` and labels: its conversation's).
    fn message(message: &Message, thread: &Summary) -> Probe {
        let people = |list: &[mail::Person]| list.iter().map(pair).collect::<Vec<_>>();
        let mut to = people(&message.to);
        // Gmail's To: also the address it was delivered to, when that is in neither field.
        for address in &message.delivered_to {
            if !message
                .to
                .iter()
                .chain(&message.cc)
                .any(|p| p.address.eq_ignore_ascii_case(address))
            {
                to.push((String::new(), address.clone()));
            }
        }
        let mut text = format!(
            "{} {} {} {}",
            message.from.name, message.from.address, thread.subject, message.snippet
        );
        for person in message.to.iter().chain(&message.cc) {
            text.push(' ');
            text.push_str(&person.name);
            text.push(' ');
            text.push_str(&person.address);
        }
        for attachment in &message.attachments {
            text.push(' ');
            text.push_str(&attachment.name);
        }
        for block in &message.blocks {
            text.push('\n');
            text.push_str(&block.text);
        }
        if let Some(html) = message
            .html
            .as_deref()
            .filter(|_| message.blocks.is_empty())
        {
            text.push('\n');
            text.push_str(&crate::signature::to_text(html));
        }
        Probe {
            from: pair(&message.from),
            to: Some(to),
            cc: Some(people(&message.cc)),
            subject: message
                .protected_subject
                .clone()
                .unwrap_or_else(|| thread.subject.clone()),
            text: text.to_lowercase(),
            whole: true,
            // An invitation is a file too, as the search finds it.
            attached: Some(!message.attachments.is_empty()),
            files: Some(message.attachments.iter().map(|a| a.name.clone()).collect()),
            labels: thread.labels.clone(),
            unread: thread.unread,
            starred: thread.starred,
            day: day_of(message.timestamp_ms),
        }
    }

    /// Whether the message matches `query`: `None` when what is known cannot tell.
    fn matches(&self, query: &Query, label: &impl Fn(&str) -> Option<String>) -> Option<bool> {
        let today = query::today();
        let has = |who: &str, people: &[(String, String)]| {
            let who = who.to_lowercase();
            people.iter().any(|(name, address)| {
                name.to_lowercase().contains(&who) || address.to_lowercase().contains(&who)
            })
        };
        let from = std::slice::from_ref(&self.from);
        // Unknown (`None`) until the message itself is read.
        let known = |people: &Option<Vec<(String, String)>>, who: &str| {
            people.as_ref().map(|people| has(who, people))
        };
        let has_label = |id: &str| self.labels.iter().any(|l| l == id);
        let one = |what: &What| -> Option<bool> {
            match what {
                What::Text(word) => {
                    let found = query::starts_a_word(&self.text, &word.to_lowercase());
                    if found || self.whole {
                        Some(found)
                    } else {
                        None
                    }
                }
                What::From(who) => Some(has(who, from)),
                What::To(who) => known(&self.to, who),
                What::Cc(who) => known(&self.cc, who),
                // Others' copies never show it.
                What::Bcc(_) => Some(false),
                What::With(who) => {
                    let whole = |people: &[(String, String)]| {
                        people.iter().any(|(_, a)| a.eq_ignore_ascii_case(who))
                    };
                    if whole(from) {
                        return Some(true);
                    }
                    match (&self.to, &self.cc) {
                        (Some(to), Some(cc)) => Some(whole(to) || whole(cc)),
                        _ => None,
                    }
                }
                What::Subject(words) => {
                    Some(self.subject.to_lowercase().contains(&words.to_lowercase()))
                }
                What::Is(Flag::Unread) => Some(self.unread),
                What::Is(Flag::Read) => Some(!self.unread),
                What::Is(Flag::Starred) => Some(self.starred),
                What::Attachment => self.attached,
                What::Filename(name) => {
                    let name = name.to_lowercase();
                    self.files
                        .as_ref()
                        .map(|files| files.iter().any(|f| f.to_lowercase().contains(&name)))
                }
                What::In(place) => match place {
                    // New mail is in the inbox.
                    Place::Inbox | Place::Anywhere => Some(true),
                    Place::Sent | Place::Drafts | Place::Trash | Place::Spam | Place::Done => {
                        Some(false)
                    }
                    Place::Named(name) => Some(label(name).is_some_and(|id| has_label(&id))),
                },
                What::Since(when) => Some(self.day? >= when.day(today)?),
                What::Before(when) => Some(self.day? < when.day(today)?),
                // A word only Gmail's search knows: never settled here.
                What::Gmail(_) => None,
            }
        };
        let mut all = Some(true);
        for group in &query.groups {
            let mut any = Some(false);
            for term in &group.0 {
                let answer = one(&term.what).map(|yes| yes != term.not);
                any = match (any, answer) {
                    (Some(true), _) | (_, Some(true)) => Some(true),
                    (Some(false), Some(false)) => Some(false),
                    _ => None,
                };
            }
            all = match (all, any) {
                (Some(false), _) | (_, Some(false)) => Some(false),
                (Some(true), Some(true)) => Some(true),
                _ => None,
            };
        }
        all
    }
}

fn day_of(ms: i64) -> Option<NaiveDate> {
    chrono::DateTime::from_timestamp_millis(ms)
        .map(|t| t.with_timezone(&chrono::Local).date_naive())
}

/// The message a conversation's new mail is judged by, as a key to remember it by: its
/// latest message, when someone else wrote it and it is in the inbox. `None` for a
/// conversation whose latest message is the user's own, or that is not in the inbox.
fn latest_theirs(thread: &Summary) -> Option<String> {
    let last = thread.message_labels.last();
    let own = last.is_some_and(|labels| labels.iter().any(|l| l == "SENT" || l == "DRAFT"));
    let inbox = thread.labels.iter().any(|l| l == "INBOX");
    if own || !inbox {
        return None;
    }
    Some(match thread.message_ids.last() {
        Some(id) => id.clone(),
        None => format!("{}#{}", thread.id, thread.message_count),
    })
}

/// The account's label and folder ids as last listed (the sidebar's), when known.
fn known_places(store: &Store) -> Option<Vec<String>> {
    let meta: listing::Meta = store.load(listing::META)?;
    (!meta.labels.is_empty()).then(|| meta.labels.into_iter().map(|l| l.id).collect())
}

/// The filters ready to judge with (each with its search read), and what the label names
/// a named `in:` gives are, from the account's labels.
struct Judge {
    filters: Vec<(Filter, Query)>,
    names: Vec<(String, String)>,
    known: Option<Vec<String>>,
}

impl Judge {
    fn load(store: &Store) -> Option<(Judge, Kept)> {
        let kept = load(store);
        let filters: Vec<(Filter, Query)> = kept
            .filters
            .iter()
            .filter(|f| f.acts())
            .filter_map(|f| Some((f.clone(), f.search().ok()?)))
            .collect();
        if filters.is_empty() {
            return None;
        }
        let meta: Option<listing::Meta> = store.load(listing::META);
        let names = meta
            .map(|m| {
                m.labels
                    .into_iter()
                    .map(|l| (l.name.to_lowercase(), l.id))
                    .collect()
            })
            .unwrap_or_default();
        let known = known_places(store);
        Some((
            Judge {
                filters,
                names,
                known,
            },
            kept,
        ))
    }

    fn label(&self) -> impl Fn(&str) -> Option<String> + '_ {
        |name: &str| {
            let name = name.to_lowercase();
            self.names
                .iter()
                .find(|(n, _)| *n == name)
                .map(|(_, id)| id.clone())
        }
    }

    /// The filters a probe matches; `None` when one could match and the probe cannot tell.
    /// `since`: the time the message is dated (`None`: it just arrived), so mail that came
    /// before a filter was made is left as it was.
    fn matched(&self, probe: &Probe, since: Option<i64>) -> Option<Vec<&Filter>> {
        let label = self.label();
        let mut matched = Vec::new();
        for (filter, query) in &self.filters {
            if !filter.applies_since(since) {
                continue;
            }
            match probe.matches(query, &label) {
                Some(true) => matched.push(filter),
                Some(false) => {}
                None => return None,
            }
        }
        Some(matched)
    }

    /// Judges one conversation's new message, reading it whole when its row cannot tell
    /// (while `reads` lasts), and applies what matched. `arrived`: it just came (`screen`),
    /// whatever date it says; else (`sweep`) it is judged by its date.
    fn judge(
        &self,
        client: &mail::Client,
        thread: &Summary,
        arrived: bool,
        reads: &mut usize,
    ) -> Judged {
        let unsettled = Judged {
            tell: true,
            settled: false,
            acted: false,
        };
        let left = Judged {
            tell: true,
            settled: true,
            acted: false,
        };
        let received = thread.received_ms.unwrap_or(thread.timestamp_ms);
        let since = (!arrived).then_some(received);
        let matched = match self.matched(&Probe::row(thread), since) {
            Some(matched) => matched,
            None => {
                if *reads == 0 {
                    return unsettled;
                }
                *reads -= 1;
                let Ok(messages) = client.thread(&thread.id) else {
                    return unsettled;
                };
                let Some(latest) = messages.iter().rev().find(|m| !m.own_copy && !m.draft) else {
                    return left;
                };
                let probe = Probe::message(latest, thread);
                let label = self.label();
                self.filters
                    .iter()
                    .filter(|(f, _)| f.applies_since(since.map(|r| r.max(latest.timestamp_ms))))
                    .filter(|(_, q)| probe.matches(q, &label) == Some(true))
                    .map(|(f, _)| f)
                    .collect()
            }
        };
        let plan = Plan::of(matched, self.known.as_deref());
        if plan.is_empty() {
            return left;
        }
        let done = plan.apply(client, &thread.id);
        if done.is_err() {
            eprintln!("nimbra: a filter could not change a conversation");
        }
        // Whatever happened, it is not told as new mail when it was to leave the inbox.
        Judged {
            tell: plan.notifies(),
            settled: done.is_ok(),
            acted: done.is_ok(),
        }
    }
}

/// What judging a conversation's new message came to.
struct Judged {
    /// Still worth telling about: left in the inbox, unread.
    tell: bool,
    /// Judged for good (`false`: unknown or not done, tried again later).
    settled: bool,
    /// A filter changed it.
    acted: bool,
}

/// Filters new mail (conversations that just got some, as `rows`, with their ids): gives
/// back the ids of those still worth telling about. Blocking (network: the changes, and
/// reading a message a filter's words or recipients need).
pub fn screen(client: &mail::Client, store: &Store, rows: Vec<(String, Summary)>) -> Vec<String> {
    let Some((judge, kept)) = Judge::load(store) else {
        return rows.into_iter().map(|(id, _)| id).collect();
    };
    let mut reads = READ_AT_MOST;
    let mut handled = Vec::new();
    let told = rows
        .into_iter()
        .filter(|(_, thread)| {
            let Some(key) = latest_theirs(thread) else {
                return true;
            };
            if kept.handled.contains(&key) {
                return true;
            }
            let judged = judge.judge(client, thread, true, &mut reads);
            if judged.settled {
                handled.push(key);
            }
            judged.tell
        })
        .map(|(id, _)| id)
        .collect();
    remember(store, handled, None);
    told
}

/// Once a session for each account: filters the inbox's mail that arrived since the last
/// sweep (while Nimbra was closed), among its newest threads. Gives back how many
/// conversations a filter changed. Blocking (network: a page of the inbox, then as
/// `screen`).
pub fn sweep(client: &mail::Client, store: &Store) -> usize {
    let Some((judge, kept)) = Judge::load(store) else {
        return 0;
    };
    let Ok((threads, _)) = client.threads_page(mail::View::Inbox, None, SWEEP_PAGE, None) else {
        return 0;
    };
    let made = judge.filters.iter().map(|(f, _)| f.made_ms).min();
    let since = kept.swept_ms.max(made.unwrap_or(0) - CLOCKS_MS);
    let mut reads = READ_AT_MOST;
    let mut handled = Vec::new();
    let mut changed = 0;
    let mut newest = kept.swept_ms;
    let mut whole = true;
    for thread in &threads {
        let received = thread.received_ms.unwrap_or(thread.timestamp_ms);
        if received < since {
            continue;
        }
        let Some(key) = latest_theirs(thread) else {
            continue;
        };
        if kept.handled.contains(&key) {
            continue;
        }
        let judged = judge.judge(client, thread, false, &mut reads);
        if judged.settled {
            handled.push(key);
            newest = newest.max(received);
        } else {
            whole = false;
        }
        changed += usize::from(judged.acted);
    }
    // Only past what was all settled: what was not is looked at again next time.
    remember(store, handled, whole.then_some(newest));
    changed
}

fn remember(store: &Store, handled: Vec<String>, swept_ms: Option<i64>) {
    if handled.is_empty() && swept_ms.is_none() {
        return;
    }
    let saved = store.update(KEY, |kept: &mut Kept| {
        for key in &handled {
            if !kept.handled.contains(key) {
                kept.handled.push_back(key.clone());
            }
        }
        while kept.handled.len() > HANDLED {
            kept.handled.pop_front();
        }
        if let Some(ms) = swept_ms {
            kept.swept_ms = kept.swept_ms.max(ms);
        }
    });
    if saved.is_err() {
        eprintln!("nimbra: could not save what the filters did");
    }
}

/// Does a filter to conversations already there ("also to the ones that match now"):
/// what it does to each, with its label or folder skipped when gone. Gives back how many
/// it changed. Blocking (network: a change or two each).
pub fn apply_to(
    client: &mail::Client,
    store: &Store,
    filter: &Filter,
    threads: &[String],
) -> usize {
    let plan = Plan::of([filter], known_places(store).as_deref());
    if plan.is_empty() {
        return 0;
    }
    threads
        .iter()
        .filter(|id| plan.apply(client, id).is_ok())
        .count()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mail::Provider;
    use crate::testing::Fake;
    use std::sync::Arc;

    fn account() -> (Arc<Fake>, Arc<mail::Client>, Store) {
        let fake = Fake::new("me@example.com");
        let client: Arc<mail::Client> = fake.clone();
        (fake, client, Store::temp())
    }

    /// Saves a filter made long ago, so the fake's old mail is new to it.
    fn add(store: &Store, query: &str, set: impl FnOnce(&mut Filter)) -> Filter {
        let mut filter = Filter {
            query: query.into(),
            ..Filter::default()
        };
        set(&mut filter);
        let saved = save(store, filter).unwrap();
        store
            .update(KEY, |kept: &mut Kept| {
                for f in &mut kept.filters {
                    f.made_ms = 0;
                }
            })
            .unwrap();
        saved
    }

    fn fresh(ids: &[&str]) -> Vec<String> {
        ids.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn new_mail_that_matches_is_filed_and_never_notifies() {
        let (fake, client, store) = account();
        let label = fake.create_label("Deliveries").unwrap().id;
        add(&store, "from:parcel", |f| {
            f.archive = true;
            f.read = true;
            f.labels = vec![label.clone()];
        });
        fake.add(Fake::thread("parcel", &["INBOX", "UNREAD"], 5));
        fake.add(Fake::thread("ana", &["INBOX", "UNREAD"], 6));
        let told = crate::blocking::screen(&*client, &store, fresh(&["parcel", "ana"]));
        assert_eq!(told, ["ana"]);
        assert_eq!(fake.labels_of("parcel"), [label]);
        assert_eq!(fake.labels_of("ana"), ["INBOX", "UNREAD"]);
    }

    #[test]
    fn a_label_or_a_star_alone_leaves_it_new_mail_worth_telling_about() {
        let (fake, client, store) = account();
        let label = fake.create_label("Family").unwrap().id;
        add(&store, "from:mum", |f| {
            f.labels = vec![label.clone()];
            f.star = true;
        });
        fake.add(Fake::thread("mum", &["INBOX", "UNREAD"], 5));
        assert_eq!(
            crate::blocking::screen(&*client, &store, fresh(&["mum"])),
            ["mum"]
        );
        let labels = fake.labels_of("mum");
        assert!(labels.contains(&label) && labels.contains(&"STARRED".into()));
        assert!(labels.contains(&"INBOX".into()));
    }

    #[test]
    fn each_message_is_filtered_once_so_one_put_back_stays() {
        let (fake, client, store) = account();
        add(&store, "from:news", |f| f.archive = true);
        let mut news = Fake::thread("news", &["INBOX", "UNREAD"], 5);
        news.message_ids = vec!["a@news".into()];
        fake.add(news.clone());
        crate::blocking::screen(&*client, &store, fresh(&["news"]));
        assert_eq!(fake.labels_of("news"), ["UNREAD"]);
        // The user moves it back: the same message arriving again is left.
        fake.add(news.clone());
        assert_eq!(
            crate::blocking::screen(&*client, &store, fresh(&["news"])),
            ["news"]
        );
        assert_eq!(fake.labels_of("news"), ["INBOX", "UNREAD"]);
        assert_eq!(sweep(&*client, &store), 0);
        // A new message in it is filtered.
        news.message_ids.push("b@news".into());
        news.message_count = 2;
        fake.add(news);
        crate::blocking::screen(&*client, &store, fresh(&["news"]));
        assert_eq!(fake.labels_of("news"), ["UNREAD"]);
    }

    #[test]
    fn the_users_own_reply_and_mail_outside_the_inbox_are_left() {
        let (fake, client, store) = account();
        add(&store, "subject:Subject", |f| f.archive = true);
        let mut mine = Fake::thread("mine", &["INBOX", "SENT"], 5);
        mine.message_labels = vec![vec!["INBOX".into()], vec!["SENT".into()]];
        fake.add(mine);
        fake.add(Fake::thread("filed", &["Label_9", "UNREAD"], 5));
        crate::blocking::screen(&*client, &store, fresh(&["mine", "filed"]));
        assert!(fake.asked().is_empty(), "{:?}", fake.asked());
    }

    #[test]
    fn a_sweep_leaves_mail_from_before_the_filter_but_new_mail_is_new_whatever_its_date() {
        let (fake, client, store) = account();
        save(
            &store,
            Filter {
                query: "from:old".into(),
                archive: true,
                ..Filter::default()
            },
        )
        .unwrap();
        fake.add(Fake::thread("old", &["INBOX", "UNREAD"], 5));
        assert_eq!(sweep(&*client, &store), 0);
        assert!(fake.asked().is_empty());
        // Arriving now, though its sender's clock dated it long ago.
        fake.add(Fake::thread("old2", &["INBOX", "UNREAD"], 5));
        assert!(crate::blocking::screen(&*client, &store, fresh(&["old2"])).is_empty());
    }

    #[test]
    fn words_in_the_text_and_recipients_read_the_message_only_when_needed() {
        let (fake, client, store) = account();
        add(&store, "\"body of words\"", |f| f.star = true);
        fake.add(Fake::thread("words", &["INBOX", "UNREAD"], 5));
        fake.add(Fake::thread("other", &["INBOX", "UNREAD"], 5));
        crate::blocking::screen(&*client, &store, fresh(&["words", "other"]));
        assert!(fake.labels_of("words").contains(&"STARRED".into()));
        assert!(!fake.labels_of("other").contains(&"STARRED".into()));

        // A word the subject already has settles it without reading.
        let (fake, client, store) = account();
        add(&store, "subject", |f| f.star = true);
        fake.add(Fake::thread("s", &["INBOX", "UNREAD"], 5));
        crate::blocking::screen(&*client, &store, fresh(&["s"]));
        assert_eq!(fake.downloaded.load(std::sync::atomic::Ordering::SeqCst), 0);
        assert!(fake.labels_of("s").contains(&"STARRED".into()));

        // To: the fake's mail is to me.
        let (fake, client, store) = account();
        add(&store, "to:me@example.com", |f| f.read = true);
        add(&store, "to:someone@else.example", |f| f.star = true);
        fake.add(Fake::thread("to", &["INBOX", "UNREAD"], 5));
        crate::blocking::screen(&*client, &store, fresh(&["to"]));
        assert_eq!(fake.labels_of("to"), ["INBOX"]);
    }

    #[test]
    fn several_filters_add_up_trash_wins_and_one_folder_moves() {
        let a = Filter {
            labels: vec!["A".into()],
            archive: true,
            ..Filter::default()
        };
        let b = Filter {
            labels: vec!["B".into()],
            read: true,
            ..Filter::default()
        };
        let plan = Plan::of([&a, &b], None);
        assert_eq!(plan.labels, ["A", "B"]);
        assert!(plan.archive && plan.read && !plan.notifies());

        let one = Filter {
            move_to: Some("Work".into()),
            ..Filter::default()
        };
        let two = Filter {
            move_to: Some("Later".into()),
            ..Filter::default()
        };
        assert_eq!(Plan::of([&one, &two], None).folder.as_deref(), Some("Work"));

        let trash = Filter {
            trash: true,
            ..Filter::default()
        };
        let (fake, client, _) = account();
        fake.add(Fake::thread("t", &["INBOX", "UNREAD"], 1));
        Plan::of([&a, &trash], None).apply(&*client, "t").unwrap();
        assert_eq!(fake.asked(), [("t".to_string(), "Trash".to_string())]);
    }

    #[test]
    fn a_folder_move_leaves_the_inbox_in_one_change_after_the_star() {
        let (fake, client, _) = account();
        fake.add(Fake::thread("t", &["INBOX", "UNREAD"], 1));
        let filter = Filter {
            move_to: Some("Work".into()),
            star: true,
            read: true,
            ..Filter::default()
        };
        Plan::of([&filter], None).apply(&*client, "t").unwrap();
        let asked: Vec<String> = fake.asked().into_iter().map(|(_, a)| a).collect();
        assert_eq!(
            asked,
            ["Star", "relabel +[\"Work\"] -[\"INBOX\", \"UNREAD\"]"]
        );
    }

    #[test]
    fn a_filter_kept_with_one_label_reads_as_a_list() {
        let old: Filter =
            serde_json::from_str(r#"{"id":"f1","query":"from:a","label":"L"}"#).unwrap();
        assert_eq!(old.labels, ["L"]);
        let none: Filter = serde_json::from_str(r#"{"id":"f1","query":"a","label":null}"#).unwrap();
        assert!(none.labels.is_empty());
        let back: Filter = serde_json::from_str(&serde_json::to_string(&old).unwrap()).unwrap();
        assert_eq!(back, old);
    }

    #[test]
    fn a_label_that_is_gone_is_skipped_and_a_move_to_it_stays_in_the_inbox() {
        let gone = Filter {
            move_to: Some("Old".into()),
            labels: vec!["Gone".into()],
            ..Filter::default()
        };
        let known = vec!["Work".to_string()];
        assert!(Plan::of([&gone], Some(&known)).is_empty());
        let mixed = Filter {
            move_to: Some("Old".into()),
            read: true,
            ..Filter::default()
        };
        let plan = Plan::of([&mixed], Some(&known));
        assert!(plan.folder.is_none() && plan.read && !plan.archive);
    }

    #[test]
    fn a_filter_must_match_something_and_do_something() {
        let store = Store::temp();
        let refused = |query: &str, act: bool| {
            save(
                &store,
                Filter {
                    query: query.into(),
                    star: act,
                    ..Filter::default()
                },
            )
            .is_err()
        };
        assert!(refused("", true));
        assert!(refused("-from:a", true));
        assert!(refused("from:a", false));
        assert!(!refused("from:a -subject:b", true));
        // Trash leaves nothing else to move.
        let saved = save(
            &store,
            Filter {
                query: "x".into(),
                trash: true,
                archive: true,
                move_to: Some("W".into()),
                ..Filter::default()
            },
        )
        .unwrap();
        assert!(!saved.archive && saved.move_to.is_none());
        // Edits keep their place, id and time; deletes and reorders by id.
        let mut edited = saved.clone();
        edited.query = "y".into();
        save(&store, edited).unwrap();
        let kept = list(&store);
        assert_eq!(
            (kept.len(), kept[1].query.as_str(), kept[1].made_ms),
            (2, "y", saved.made_ms)
        );
        reorder(&store, &saved.id, 0).unwrap();
        assert_eq!(list(&store)[0].id, saved.id);
        delete(&store, &saved.id).unwrap();
        assert_eq!(list(&store).len(), 1);
    }

    #[test]
    fn nothing_is_asked_while_the_account_has_no_filters() {
        let (fake, client, store) = account();
        fake.add(Fake::thread("ana", &["INBOX", "UNREAD"], 1));
        fake.offline
            .store(true, std::sync::atomic::Ordering::SeqCst);
        assert_eq!(
            crate::blocking::screen(&*client, &store, fresh(&["ana"])),
            ["ana"]
        );
        assert_eq!(sweep(&*client, &store), 0);
    }

    #[test]
    fn a_change_that_fails_is_tried_again_and_still_never_notifies() {
        let (fake, client, store) = account();
        add(&store, "from:parcel", |f| f.archive = true);
        fake.add(Fake::thread("parcel", &["INBOX", "UNREAD"], 5));
        fake.refused_threads.lock().unwrap().push("parcel".into());
        assert!(crate::blocking::screen(&*client, &store, fresh(&["parcel"])).is_empty());
        assert_eq!(fake.labels_of("parcel"), ["INBOX", "UNREAD"]);
        fake.refused_threads.lock().unwrap().clear();
        assert_eq!(sweep(&*client, &store), 1);
        assert_eq!(fake.labels_of("parcel"), ["UNREAD"]);
    }

    #[test]
    fn a_sweep_catches_up_on_mail_that_came_while_closed_once() {
        let (fake, client, store) = account();
        add(&store, "from:a@example.com", |f| f.read = true);
        fake.add(Fake::thread("a", &["INBOX", "UNREAD"], 5));
        fake.add(Fake::thread("b", &["INBOX", "UNREAD"], 6));
        assert_eq!(sweep(&*client, &store), 1);
        assert_eq!(fake.labels_of("a"), ["INBOX"]);
        fake.add(Fake::thread("a", &["INBOX", "UNREAD"], 5));
        assert_eq!(sweep(&*client, &store), 0, "looked at once");
    }

    #[test]
    fn apply_to_does_a_filter_to_conversations_already_there() {
        let (fake, client, store) = account();
        fake.add(Fake::thread("x", &["INBOX", "UNREAD"], 5));
        fake.add(Fake::thread("y", &["INBOX", "UNREAD"], 5));
        let filter = Filter {
            query: "q".into(),
            archive: true,
            ..Filter::default()
        };
        assert_eq!(apply_to(&*client, &store, &filter, &fresh(&["x", "y"])), 2);
        assert_eq!(fake.labels_of("y"), ["UNREAD"]);
    }
}
