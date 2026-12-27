//! Scam and look-alike warnings, worked out on the device with no list of brands: a message
//! is weighed against the senders the user already gets genuine mail from (`Senders`) and
//! against itself (who its name and links say it is, against where it came from).
//!
//! A strong sign alone gives `Level::Strong`. A sign about the sender's domain gives only
//! `Level::Quiet`, and only for a domain new to the user with nothing to show it belongs to
//! the company it resembles: a company's own second domain looks the same on its first
//! message. Weak signs (`Sign::RepliesElsewhere`, `Sign::FirstFromDomain`) never warn
//! alone; they only add reasons. Nothing here ever says a message is safe.

use std::collections::{HashMap, HashSet};

use serde::{Deserialize, Serialize};

use crate::avatars::is_personal;
use crate::listing::Header;
use crate::mail::{Attachment, Authenticity, Message, Person, organisation};
use crate::rich::{Block, Kind};

const DAY_MS: i64 = 86_400_000;
/// Different days a domain's genuine mail must arrive on, and how far apart the first and
/// last of them, before it is familiar: a scammer can't earn it with a few quick messages.
const FAMILIAR_DAYS: usize = 3;
const FAMILIAR_SPAN_DAYS: i64 = 14;
/// Recent days kept per domain, so a day is counted once.
const DAYS_KEPT: usize = 8;
const MOST_DOMAINS: usize = 4000;
/// Past `MOST_DOMAINS`, pruned down to this many, so a full history isn't sorted per message.
const PRUNED_TO: usize = 3600;
/// The shortest company name (a domain's label) compared: shorter ones match by chance.
const SHORTEST_NAME: usize = 4;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Level {
    /// One line under the sender, initials in place of a logo.
    Quiet,
    /// A banner, and a shield in place of the sender's picture.
    Strong,
}

/// A reason, as the app words it. Domains are organisational domains (`mail::organisation`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "sign", rename_all = "snake_case")]
pub enum Sign {
    /// One or two letters off a domain the user knows, or the same name written with
    /// letters that only look alike (`paypa1.com`, Cyrillic `о`). Strong.
    LookAlike { domain: String, like: String },
    /// A known company's name inside a new domain (`verify-shopify.com`). Quiet.
    NameInDomain { domain: String, like: String },
    /// A known domain's name under another ending (`shopify.co`). Quiet.
    OtherEnding { domain: String, like: String },
    /// The sender's name is a company the message links to, or that the user knows, and the
    /// mail came from a new domain of another company. Quiet, but weak when the message also
    /// links to that company's site (`linked_back`): booking and receipt services write for
    /// companies that way every day.
    ClaimsCompany {
        name: String,
        domain: String,
        site: String,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        linked_back: bool,
    },
    /// A company's name sent from a personal mailbox (Gmail, iCloud and the like). Strong.
    PersonalMailbox {
        name: String,
        address: String,
        site: String,
    },
    /// A link whose text is one web address and which opens another site. Strong when the
    /// sender passes for the shown site's company from a domain new to the user; otherwise
    /// weak, as real mail's links go through click tracking and redirects every day.
    LinkMismatch {
        shown: String,
        opens: String,
        #[serde(default)]
        strong: bool,
    },
    /// A link whose text is one web address and which opens a look-alike of it
    /// (`wwwexample.com` for `example.com`, `paypa1.com`). Strong.
    LinkLookAlike { shown: String, opens: String },
    /// A link to a bare number address. Strong.
    NumberLink { opens: String },
    /// The user's provider says DMARC failed for the From domain. Strong when the domain's
    /// policy refuses or quarantines such mail (`enforced`); otherwise weak, as mailing lists
    /// and forwarding break it every day.
    FailedChecks {
        domain: String,
        #[serde(default)]
        enforced: bool,
    },
    /// The sender's name is someone the user writes to, from an address that isn't one of
    /// theirs and that the user never wrote to. Strong.
    KnownName {
        name: String,
        address: String,
        usual: String,
    },
    /// The sender's name is a company, but the address is empty or can't be read. Strong.
    UnreadableSender { name: String, site: String },
    /// The message names a company, and a link opens a page on a service where anyone can
    /// make one (`web.app`, `github.io`: the Public Suffix List's private part). Strong.
    HostedPage { site: String, opens: String },
    /// An email address in the sender's name that isn't theirs. Strong.
    AddressInName { name: String },
    /// A file made to look like another kind (`invoice.pdf.exe`, a right-to-left mark), or a
    /// program or web page sent by a new sender. Strong.
    RiskyFile { name: String },
    /// Replies go to a domain other than the sender's, to an address never written to. Weak.
    RepliesElsewhere { address: String },
    /// The first genuine mail from this domain. Weak.
    FirstFromDomain { domain: String },
}

impl Sign {
    fn level(&self) -> Option<Level> {
        match self {
            Sign::NameInDomain { .. }
            | Sign::OtherEnding { .. }
            | Sign::ClaimsCompany {
                linked_back: false, ..
            } => Some(Level::Quiet),
            Sign::RepliesElsewhere { .. }
            | Sign::ClaimsCompany { .. }
            | Sign::FirstFromDomain { .. }
            | Sign::LinkMismatch { strong: false, .. }
            | Sign::FailedChecks {
                enforced: false, ..
            } => None,
            _ => Some(Level::Strong),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Verdict {
    pub level: Level,
    /// The strongest first.
    pub signs: Vec<Sign>,
}

/// What the user's own mail says of a domain.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct Seen {
    /// The latest days (since the epoch) genuine mail came from it, newest first: enough to
    /// count each day once.
    #[serde(default)]
    days: Vec<i64>,
    /// The earliest such day, and on how many days in all.
    #[serde(default)]
    first: Option<i64>,
    #[serde(default)]
    count: usize,
    /// The user wrote to someone there.
    #[serde(default)]
    wrote: bool,
}

impl Seen {
    /// Familiar: genuine mail on `FAMILIAR_DAYS` days at least `FAMILIAR_SPAN_DAYS` apart
    /// (a daily sender gets there in two weeks), or written to.
    fn known(&self) -> bool {
        let (Some(&last), Some(&oldest)) = (self.days.first(), self.days.last()) else {
            return self.wrote;
        };
        let first = self.first.unwrap_or(oldest).min(oldest);
        let count = self.count.max(self.days.len());
        self.wrote || (count >= FAMILIAR_DAYS && last - first >= FAMILIAR_SPAN_DAYS)
    }

    fn last(&self) -> i64 {
        self.days.first().copied().unwrap_or(0)
    }
}

/// The domains the user gets genuine mail from (DMARC passed for them) or writes to, and the
/// senders they chose to trust. Kept with the account's contacts, on the device only, so
/// deleting mail doesn't forget them.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Senders {
    #[serde(default)]
    domains: HashMap<String, Seen>,
    /// Domains, or addresses at a personal mail provider, trusted by the user.
    #[serde(default)]
    trusted: Vec<String>,
    /// Domains the user reported as phishing: never familiar again, never trusted.
    #[serde(default)]
    reported: Vec<String>,
    /// Addresses at personal mail providers the user wrote to (`wrote`).
    #[serde(default)]
    wrote_personal: HashSet<String>,
    /// The user's own organisational domains (not personal providers).
    #[serde(default, skip)]
    own: Vec<String>,
    /// The personal mail providers the user's own addresses are at (`gmail.com`): compared
    /// against as a known company is, never a known sender.
    #[serde(default, skip)]
    provider: Vec<String>,
    /// The people the user wrote to: each one's name, as `name_key` gives it, and address.
    #[serde(default, skip)]
    people: Vec<(String, String)>,
    /// Every address the user wrote to.
    #[serde(default, skip)]
    wrote_to: HashSet<String>,
}

impl Senders {
    /// Notes genuine mail from `address` (DMARC passed for its domain) at `at_ms`.
    pub fn heard(&mut self, address: &str, at_ms: i64) -> bool {
        let Some(org) = org_of(address).filter(|org| !is_personal(org)) else {
            return false;
        };
        if self.reported.contains(&org) {
            return false;
        }
        let day = at_ms.div_euclid(DAY_MS);
        let fresh = !self.domains.contains_key(&org);
        let seen = self.domains.entry(org).or_default();
        if seen.days.contains(&day) {
            return false;
        }
        // Past the days kept, a day is counted only when older than any counted yet (the
        // history fill reads newest first); one between may have been counted before.
        let place = seen.days.partition_point(|d| *d > day);
        if place >= DAYS_KEPT {
            if seen.first.is_some_and(|first| day < first) {
                seen.first = Some(day);
                seen.count += 1;
                return true;
            }
            return false;
        }
        seen.count = seen.count.max(seen.days.len()) + 1;
        seen.first = Some(seen.first.map_or(day, |first| first.min(day)));
        seen.days.insert(place, day);
        seen.days.truncate(DAYS_KEPT);
        if fresh {
            self.prune();
        }
        true
    }

    /// Notes that the user wrote to `address`.
    pub fn wrote(&mut self, address: &str) -> bool {
        let Some(org) = org_of(address) else {
            return false;
        };
        if is_personal(&org) {
            return self.wrote_personal.len() < MOST_DOMAINS
                && self.wrote_personal.insert(address.trim().to_lowercase());
        }
        let seen = self.domains.entry(org).or_default();
        let changed = !seen.wrote;
        seen.wrote = true;
        changed
    }

    /// Trusts `address`'s domain, or the address itself at a personal mail provider.
    pub fn trust(&mut self, address: &str) {
        let address = address.trim().to_lowercase();
        let entry = match org_of(&address) {
            Some(org) if !is_personal(&org) => org,
            _ => address,
        };
        self.reported.retain(|r| *r != entry);
        if !self.trusted.contains(&entry) {
            self.trusted.push(entry);
        }
    }

    /// Reported as phishing: `address`'s domain is forgotten and never becomes familiar, and
    /// the sender is no longer trusted.
    pub fn report(&mut self, address: &str) {
        let address = address.trim().to_lowercase();
        let org = org_of(&address);
        self.trusted
            .retain(|t| *t != address && Some(t) != org.as_ref());
        if let Some(org) = org.filter(|org| !is_personal(org)) {
            if self.domains.get(&org).is_some_and(|seen| seen.wrote) {
                return;
            }
            self.domains.remove(&org);
            if !self.reported.contains(&org) {
                self.reported.push(org);
            }
        }
    }

    /// What is left once the mail kept on the device is cleared: only the senders the user
    /// chose to trust.
    pub fn forget(self) -> Self {
        Senders {
            trusted: self.trusted,
            reported: self.reported,
            wrote_personal: self.wrote_personal,
            ..Senders::default()
        }
    }

    pub fn set_own(&mut self, addresses: &[String]) {
        let orgs: Vec<String> = addresses.iter().filter_map(|a| org_of(a)).collect();
        (self.provider, self.own) = orgs.into_iter().partition(|org| is_personal(org));
    }

    /// The people the user wrote to, by name and address (from their contacts).
    pub fn set_people<'a>(&mut self, people: impl IntoIterator<Item = (&'a str, &'a str)>) {
        self.people.clear();
        self.wrote_to.clear();
        for (name, address) in people {
            let address = address.trim().to_lowercase();
            if let Some(key) = name_key(name) {
                self.people.push((key, address.clone()));
            }
            self.wrote_to.insert(address);
        }
    }

    fn trusts(&self, address: &str, org: Option<&str>) -> bool {
        let address = address.trim().to_lowercase();
        self.trusted
            .iter()
            .any(|t| *t == address || org.is_some_and(|org| t == org))
    }

    fn known(&self, org: &str) -> bool {
        self.own.iter().any(|o| o == org) || self.domains.get(org).is_some_and(Seen::known)
    }

    /// The companies a sender may pass for: the user's own, their mail provider's, and the
    /// domains they know.
    fn known_orgs(&self) -> impl Iterator<Item = &str> {
        self.own
            .iter()
            .chain(&self.provider)
            .map(String::as_str)
            .chain(
                self.domains
                    .iter()
                    .filter(|(_, seen)| seen.known())
                    .map(|(org, _)| org.as_str()),
            )
    }

    /// Past the limit, the domains heard from longest ago go, never ones written to.
    fn prune(&mut self) {
        if self.domains.len() <= MOST_DOMAINS {
            return;
        }
        let mut lasts: Vec<i64> = self
            .domains
            .values()
            .filter(|s| !s.wrote)
            .map(Seen::last)
            .collect();
        lasts.sort_unstable();
        let excess = self.domains.len() - PRUNED_TO;
        if let Some(&cut) = lasts.get(excess.saturating_sub(1)) {
            self.domains.retain(|_, s| s.wrote || s.last() > cut);
        }
    }
}

/// What a message holds that the checks read: from a message just read (`of_message`) or a
/// kept one (`of_header`).
pub struct Input<'a> {
    pub from: &'a Person,
    pub reply_to: Option<&'a Person>,
    pub attachments: &'a [Attachment],
    pub unsubscribe: Option<&'a str>,
    pub authenticity: Authenticity,
    pub signers: &'a [String],
    pub enforced: bool,
    pub blocks: &'a [Block],
    pub own_copy: bool,
    pub draft: bool,
    /// The user wrote to this sender in the same conversation (`answered`): a reply from the
    /// user clears them as one they write to.
    pub answered: bool,
}

/// Whether one of `mine` (the user's own messages in a conversation) went to `from`.
pub fn answered<'h>(from: &str, mine: impl IntoIterator<Item = &'h Header>) -> bool {
    let from = from.trim();
    !from.is_empty()
        && mine.into_iter().any(|h| {
            h.to.iter()
                .chain(&h.cc)
                .chain(&h.bcc)
                .any(|p| p.address.trim().eq_ignore_ascii_case(from))
        })
}

impl<'a> Input<'a> {
    pub fn of_message(m: &'a Message) -> Self {
        Input {
            from: &m.from,
            reply_to: m.reply_to.as_ref(),
            attachments: &m.attachments,
            unsubscribe: m.unsubscribe.as_deref(),
            authenticity: m.authenticity,
            signers: &m.signers,
            enforced: m.enforced,
            blocks: &m.blocks,
            own_copy: m.own_copy,
            draft: m.draft,
            answered: false,
        }
    }

    pub fn of_header(h: &'a Header, blocks: &'a [Block]) -> Self {
        Input {
            from: &h.from,
            reply_to: h.reply_to.as_ref(),
            attachments: &h.attachments,
            unsubscribe: h.unsubscribe.as_deref(),
            authenticity: h.authenticity,
            signers: &h.signers,
            enforced: h.enforced,
            blocks,
            own_copy: h.own_copy,
            draft: h.draft,
            answered: false,
        }
    }
}

/// What a message gives reason to warn about, weighed against `senders`. `None` for the
/// user's own mail and for nothing found (which never means safe).
pub fn check(message: &Input, senders: &Senders) -> Option<Verdict> {
    if message.own_copy || message.draft {
        return None;
    }
    let from = message.from.address.trim().to_lowercase();
    let from_org = org_of(&from);
    let personal = from_org.as_deref().is_some_and(is_personal);
    let trusted = senders.trusts(&from, from_org.as_deref());
    let wrote_to = message.answered
        || senders.wrote_to.contains(&from)
        || senders.wrote_personal.contains(&from);
    let proven = |org: &str| message.signers.iter().any(|s| s == org);
    // Cleared of looking like someone else: the user's own domain, a domain they write to,
    // or an address they write to. Familiar mail alone never clears a look-alike: a patient
    // scammer can earn that.
    let cleared = match from_org.as_deref() {
        Some(org) if !personal => {
            senders.own.iter().any(|o| o == org)
                || senders.domains.get(org).is_some_and(|seen| seen.wrote)
        }
        Some(_) => wrote_to,
        None => false,
    };
    // New to the user: a domain without genuine mail on enough days, or anyone at a personal
    // provider not trusted or written to (an address there says nothing of who it is).
    let new = match from_org.as_deref() {
        Some(org) if !personal => !senders.known(org),
        Some(_) => !trusted && !wrote_to,
        None => false,
    };
    let mut signs = Vec::new();

    let links = links(message);
    for file in message.attachments {
        if tricky_file(&file.name) || (new && !trusted && risky_file(&file.name)) {
            signs.push(Sign::RiskyFile {
                name: file.name.clone(),
            });
        }
    }
    if trusted {
        return verdict(signs);
    }
    let listed = message.unsubscribe.is_some();
    if message.authenticity == Authenticity::Fail {
        if let Some(org) = &from_org {
            signs.push(Sign::FailedChecks {
                domain: org.clone(),
                enforced: message.enforced,
            });
        }
    }
    let name = message.from.name.trim();
    if let Some(inside) = address_in(name) {
        let inside_org = org_of(&inside);
        // The same company's other domain (`no-reply@clinicpay.com` from clinicpay-mail.com).
        let related = match (&inside_org, &from_org) {
            (Some(a), Some(b)) => {
                label(a) == label(b) || resembles(a, b).is_some() || resembles(b, a).is_some()
            }
            _ => false,
        };
        if inside_org != from_org && !related {
            signs.push(Sign::AddressInName {
                name: name.to_string(),
            });
        }
    }
    // Someone the user writes to, by name, from an address of no one they write to.
    if let (false, Some(key)) = (wrote_to, name_key(name)) {
        let usual: Vec<&str> = senders
            .people
            .iter()
            .filter(|(k, _)| *k == key)
            .map(|(_, address)| address.as_str())
            .collect();
        let colleague = !personal && usual.iter().any(|u| org_of(u) == from_org);
        // Only from a personal mailbox: services write in a person's name every day
        // (`via DocuSign`, a travel app's invitation, a shop's account manager).
        if let (Some(first), false, true) = (usual.first(), colleague, personal) {
            signs.push(Sign::KnownName {
                name: name.to_string(),
                address: from.clone(),
                usual: first.to_string(),
            });
        }
    }
    let allowed = allowances(message);
    for link in &links {
        let Some(href) = unwrapped(&link.href) else {
            continue;
        };
        let Ok(url) = url::Url::parse(&href) else {
            continue;
        };
        match url.host() {
            Some(url::Host::Ipv4(_) | url::Host::Ipv6(_)) => {
                signs.push(Sign::NumberLink {
                    opens: url.host_str().unwrap_or_default().to_string(),
                });
                continue;
            }
            Some(url::Host::Domain(_)) => {}
            None => continue,
        }
        if let Some((shown, opens)) = link_warning(&link.text, &href, &allowed) {
            if imitates(&shown, &opens) && (new || !cleared) {
                signs.push(Sign::LinkLookAlike { shown, opens });
            } else {
                let passes_for = from_org.as_deref() != Some(shown.as_str())
                    && !proven(&shown)
                    && words(name).iter().any(|w| *w == skeleton(&label(&shown)));
                signs.push(Sign::LinkMismatch {
                    strong: new && passes_for,
                    shown,
                    opens,
                });
            }
        }
    }

    // Who the message says it is: a company it links to or shows pictures from, named by the
    // sender; or a company the user knows, when the name is that company and no one else
    // ("PayPal", "PayPal Support", never "Mark Chase").
    let mut linked: Vec<String> = links
        .iter()
        .filter_map(|l| unwrapped(&l.href).and_then(|h| host_org(&h)))
        .chain(images(message).filter_map(|src| host_org(&src)))
        .filter(|org| Some(org) != from_org.as_ref() && !is_personal(org))
        .collect();
    linked.sort();
    linked.dedup();
    let pictured: Vec<String> = images(message).filter_map(|src| host_org(&src)).collect();
    let name_words = words(name);
    let named = |org: &str| name_words.iter().any(|w| *w == skeleton(&label(org)));
    let claimable = |org: &str| {
        label(org).chars().count() >= SHORTEST_NAME
            && Some(org) != from_org.as_deref()
            && !proven(org)
    };
    // Replies go to the company the name claims: a booking, receipt or newsletter service
    // writing for that company, not someone passing for it.
    let replies_back = |site: &str| {
        message
            .reply_to
            .and_then(|p| org_of(p.address.trim()))
            .is_some_and(|org| org == site)
    };
    // "Ana via DocuSign": a service writing for someone, not passing for anyone.
    let on_behalf = name.to_lowercase().split_whitespace().any(|w| w == "via");
    let claimed = (!wrote_to && !on_behalf)
        .then(|| {
            linked
                .iter()
                .map(String::as_str)
                .find(|org| claimable(org) && named(org))
                .or_else(|| {
                    senders
                        .known_orgs()
                        .find(|org| claimable(org) && names_company(name, &label(org)))
                })
                .map(str::to_string)
        })
        .flatten();
    if let (Some(site), None) = (&claimed, &from_org) {
        signs.push(Sign::UnreadableSender {
            name: name.to_string(),
            site: site.clone(),
        });
    }
    if let (Some(site), true) = (&claimed, new || from_org.is_none()) {
        if let Some(opens) = links
            .iter()
            .filter_map(|l| unwrapped(&l.href).and_then(|h| host_org(&h)))
            .find(|org| hosted(org) && Some(org) != from_org.as_ref())
        {
            signs.push(Sign::HostedPage {
                site: site.clone(),
                opens,
            });
        }
    }
    if let (Some(site), Some(org)) = (&claimed, &from_org) {
        if personal {
            signs.push(Sign::PersonalMailbox {
                name: name.to_string(),
                address: from.clone(),
                site: site.clone(),
            });
        } else if new
            && !official(Some(org))
            && senders.known_orgs().any(|known| known == site)
            && !replies_back(site)
        {
            signs.push(Sign::ClaimsCompany {
                name: name.to_string(),
                domain: org.clone(),
                site: site.clone(),
                linked_back: linked.iter().any(|l| l == site),
            });
        }
    }

    // The domain itself, against the companies the user knows, when the message passes for
    // that company: by its name, or (for a close spelling) by its links or pictures. The
    // same name in other letters needs nothing more.
    if let (false, false, Some(org)) = (
        cleared || official(from_org.as_deref()),
        personal,
        &from_org,
    ) {
        let found = senders
            .known_orgs()
            .filter(|known| *known != org && !proven(known))
            .find_map(|known| {
                let sign = resembles(org, known)?;
                let shown = named(known) || pictured.iter().any(|p| p == known);
                let ok = match &sign {
                    Sign::LookAlike { .. } if skeleton(&label(org)) == skeleton(&label(known)) => {
                        true
                    }
                    Sign::LookAlike { .. } => shown || linked.iter().any(|l| l == known),
                    _ => new && shown,
                };
                ok.then_some(sign)
            });
        signs.extend(found);
    }

    if let Some(reply) = message.reply_to {
        let address = reply.address.trim().to_lowercase();
        if !listed && org_of(&address) != from_org && !address.is_empty() {
            signs.push(Sign::RepliesElsewhere { address });
        }
    }
    if new && !personal && !signs.is_empty() {
        if let Some(org) = &from_org {
            signs.push(Sign::FirstFromDomain {
                domain: org.clone(),
            });
        }
    }
    verdict(signs)
}

/// For a reply to a message: the address its replies go to (Reply-To), when that is
/// somewhere new, so the composer can say so and offer the sender's own address. Not for
/// list mail, an address the user wrote to or trusts, or a company's domain they know.
pub fn replies_elsewhere(message: &Input, senders: &Senders) -> Option<String> {
    if message.own_copy || message.draft || message.unsubscribe.is_some() {
        return None;
    }
    let address = message.reply_to?.address.trim().to_lowercase();
    let from = message.from.address.trim().to_lowercase();
    if address.is_empty() || address == from {
        return None;
    }
    let org = org_of(&address);
    let personal = org.as_deref().is_none_or(is_personal);
    if !personal && org == org_of(&from) {
        return None;
    }
    let known = !personal && org.as_deref().is_some_and(|org| senders.known(org));
    let wrote = senders.wrote_to.contains(&address) || senders.wrote_personal.contains(&address);
    (!known && !wrote && !senders.trusts(&address, org.as_deref())).then_some(address)
}

/// A message the checks would warn about, for `report`.
#[derive(Clone, Debug)]
pub struct Found {
    pub subject: String,
    pub from: Person,
    pub date_ms: i64,
    /// Whether its text was kept, so its links were read too; otherwise only what the list
    /// knows of its sender was.
    pub full: bool,
    pub verdict: Verdict,
}

/// A count-only run over the mail kept on the device: what the checks would say, before any
/// warning shows. Nothing leaves the device and nothing in the mail changes.
#[derive(Clone, Debug, Default)]
pub struct Report {
    /// Conversations looked at, and how many of them had their text kept.
    pub checked: usize,
    pub full: usize,
    pub found: Vec<Found>,
}

/// `Report` over the conversations of `views` that `db` keeps, at most `most` of each, as
/// `check` would see their latest message not written by the user (`own`: their
/// addresses). Blocking (disk).
pub fn report(
    db: &crate::mailstore::MailStore,
    senders: &Senders,
    own: &[String],
    views: &[crate::mail::View],
    most: usize,
) -> anyhow::Result<Report> {
    let mine = |header: &Header| {
        header.own_copy
            || header.draft
            || own
                .iter()
                .any(|o| o.eq_ignore_ascii_case(header.from.address.trim()))
    };
    let mut report = Report::default();
    let mut seen = HashSet::new();
    for view in views {
        let mut cursor: Option<String> = None;
        let mut taken = 0;
        loop {
            let page = db.page(*view, None, cursor.as_deref(), 200)?;
            for row in &page.rows {
                let Some(id) = row.id.clone() else { continue };
                if !seen.insert(id) {
                    continue;
                }
                taken += 1;
                report.checked += 1;
                let thread = db.thread_listed(row)?.filter(|t| t.loaded);
                let found = match &thread {
                    Some(thread) => {
                        report.full += 1;
                        std::iter::once((&thread.header, &thread.body[..]))
                            .chain(thread.earlier.iter().map(|e| (&e.header, &e.blocks[..])))
                            .find(|(header, _)| !mine(header))
                            .and_then(|(header, blocks)| {
                                let input = Input {
                                    answered: answered(
                                        &header.from.address,
                                        std::iter::once(&thread.header)
                                            .chain(thread.earlier.iter().map(|e| &e.header))
                                            .filter(|h| mine(h)),
                                    ),
                                    ..Input::of_header(header, blocks)
                                };
                                let verdict = check(&input, senders)?;
                                Some((header.from.clone(), header.date_ms, true, verdict))
                            })
                    }
                    None => {
                        let header = Header {
                            from: Person {
                                name: row.sender.clone(),
                                address: row.sender_address.clone(),
                            },
                            authenticity: row.authenticity,
                            ..Header::default()
                        };
                        (!header.from.address.is_empty() && !mine(&header))
                            .then(|| check(&Input::of_header(&header, &[]), senders))
                            .flatten()
                            .map(|verdict| (header.from, row.timestamp_ms, false, verdict))
                    }
                };
                if let Some((from, date_ms, full, verdict)) = found {
                    report.found.push(Found {
                        subject: row.subject.clone(),
                        from,
                        date_ms,
                        full,
                        verdict,
                    });
                }
            }
            cursor = page.cursor;
            if cursor.is_none() || page.at_edge || page.rows.is_empty() || taken >= most {
                break;
            }
        }
    }
    Ok(report)
}

/// The sites a message's links may open whatever their text shows: the sender's domain, the
/// domains that signed it and its unsubscribe link's (a mail service's click tracking).
fn allowances(message: &Input) -> Vec<String> {
    org_of(message.from.address.trim())
        .into_iter()
        .chain(message.signers.iter().cloned())
        .chain(message.unsubscribe.and_then(host_org))
        .collect()
}

/// For a click on a link in a message: the sites it may open without asking
/// (`link_warning`). `None` when no click in it should ask: the user's own mail, and senders
/// they trust.
pub fn link_allowances(message: &Input, senders: &Senders) -> Option<Vec<String>> {
    if message.own_copy || message.draft {
        return None;
    }
    let from = message.from.address.trim().to_lowercase();
    if senders.trusts(&from, org_of(&from).as_deref()) {
        return None;
    }
    Some(allowances(message))
}

/// The site a link's text shows and the other one it opens, when its text is a web address
/// and it opens a site that is neither that one nor one of `allowed` (`link_allowances`).
pub fn link_warning(text: &str, href: &str, allowed: &[String]) -> Option<(String, String)> {
    link_mismatch(text, href).filter(|(_, opens)| !allowed.contains(opens))
}

/// Whether a domain is under an ending only governments, schools or armed forces get
/// (`usps.gov`, `ox.ac.uk`): no one registers one to pass for a company.
fn official(org: Option<&str>) -> bool {
    org.and_then(|org| psl::suffix(org.as_bytes()))
        .and_then(|s| std::str::from_utf8(s.as_bytes()).ok().map(str::to_string))
        .is_some_and(|suffix| {
            suffix
                .split('.')
                .any(|part| matches!(part, "gov" | "edu" | "mil" | "ac" | "gob" | "gouv"))
        })
}

/// Whether a link's real site `opens` is made to pass for the one its text shows: the same
/// name in look-alike letters, a letter or two off, or with `www` run into it (`wwwexample.com`).
pub fn imitates(shown: &str, opens: &str) -> bool {
    if shown == opens {
        return false;
    }
    let (a, b) = (skeleton(&label(opens)), skeleton(&label(shown)));
    if a == b
        || a.strip_prefix("www")
            .is_some_and(|rest| rest.trim_start_matches('-') == b)
    {
        return true;
    }
    matches!(resembles(opens, shown), Some(Sign::LookAlike { .. }))
}

/// For a click: a link whose text shows one site and that opens a look-alike of it
/// (`imitates`), whatever the message. The rest of `link_warning` is asked only in mail
/// already warned about.
pub fn link_imitation(text: &str, href: &str, allowed: &[String]) -> Option<(String, String)> {
    link_warning(text, href, allowed).filter(|(shown, opens)| imitates(shown, opens))
}

/// The senders of the conversations `db` keeps in `views` whose mail passed DMARC, with
/// when: what the account's history of genuine senders learns from mail already on the
/// device (`Senders::heard`). At most `most` conversations of each view. Blocking (disk).
pub fn kept_senders(
    db: &crate::mailstore::MailStore,
    views: &[crate::mail::View],
    most: usize,
) -> anyhow::Result<Vec<(String, i64)>> {
    let mut found = Vec::new();
    for view in views {
        let mut cursor: Option<String> = None;
        let mut taken = 0;
        loop {
            let page = db.page(*view, None, cursor.as_deref(), 500)?;
            taken += page.rows.len();
            found.extend(
                page.rows
                    .iter()
                    .filter(|r| {
                        r.authenticity == Authenticity::Pass && !r.sender_address.is_empty()
                    })
                    .map(|r| (r.sender_address.clone(), r.timestamp_ms)),
            );
            cursor = page.cursor;
            if cursor.is_none() || page.at_edge || page.rows.is_empty() || taken >= most {
                break;
            }
        }
    }
    Ok(found)
}

/// Everyone the user wrote to, learnt from mail already on the device (`Senders::wrote`):
/// who the conversations `db` keeps in Sent went to, and in `views` those of conversations
/// the user wrote in (one of `own` among their senders, so the recipients are those of the
/// user's latest message). At most `most` conversations a view. Blocking (disk).
pub fn kept_recipients(
    db: &crate::mailstore::MailStore,
    own: &[String],
    views: &[crate::mail::View],
    most: usize,
) -> anyhow::Result<Vec<String>> {
    let mine = |address: &str| own.iter().any(|o| o.eq_ignore_ascii_case(address.trim()));
    let mut found = Vec::new();
    for view in std::iter::once(&crate::mail::View::Sent).chain(views) {
        let sent = *view == crate::mail::View::Sent;
        let mut cursor: Option<String> = None;
        let mut taken = 0;
        loop {
            let page = db.page(*view, None, cursor.as_deref(), 500)?;
            taken += page.rows.len();
            for row in &page.rows {
                if sent || row.cast.senders.iter().any(|p| mine(&p.address)) {
                    found.extend(
                        row.cast
                            .recipients
                            .iter()
                            .map(|p| p.address.trim().to_lowercase()),
                    );
                }
            }
            cursor = page.cursor;
            if cursor.is_none() || page.at_edge || page.rows.is_empty() || taken >= most {
                break;
            }
        }
    }
    found.sort();
    found.dedup();
    found.retain(|a| a.contains('@') && !mine(a));
    Ok(found)
}

/// Whether a sender's name is a company's, `label` (`paypal`), and nothing else but words a
/// company's mail goes by ("PayPal", "Pay Pal", "PayPal Customer Service"): not a person
/// who happens to share the name ("Mark Chase").
fn names_company(name: &str, label: &str) -> bool {
    let target = skeleton(label);
    let words: Vec<String> = skeleton(name)
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(str::to_string)
        .collect();
    if words.is_empty() || target.chars().count() < SHORTEST_NAME {
        return false;
    }
    let service: Vec<String> = SERVICE_WORDS.iter().map(|w| skeleton(w)).collect();
    (1..=3.min(words.len())).any(|len| {
        (0..=words.len() - len).any(|start| {
            words[start..start + len].concat() == target
                && words
                    .iter()
                    .enumerate()
                    .filter(|(i, _)| *i < start || *i >= start + len)
                    .all(|(_, w)| w.chars().count() <= 2 || service.contains(w))
        })
    })
}

/// Words a company's mail goes by beside its name. Only ever narrows `names_company`.
const SERVICE_WORDS: &[&str] = &[
    "account",
    "accounts",
    "admin",
    "alert",
    "alerts",
    "app",
    "bank",
    "billing",
    "care",
    "center",
    "centre",
    "com",
    "corp",
    "customer",
    "customers",
    "delivery",
    "department",
    "dept",
    "desk",
    "express",
    "from",
    "help",
    "helpdesk",
    "id",
    "inc",
    "info",
    "llc",
    "ltd",
    "mail",
    "member",
    "members",
    "net",
    "news",
    "noreply",
    "notice",
    "notices",
    "notification",
    "notifications",
    "official",
    "online",
    "order",
    "orders",
    "pay",
    "payment",
    "payments",
    "premium",
    "reply",
    "rewards",
    "secure",
    "security",
    "service",
    "services",
    "shop",
    "store",
    "support",
    "team",
    "the",
    "update",
    "updates",
    "verify",
    "verification",
    "via",
    "wallet",
];

/// A person's name as compared between messages: its words as skeletons, when there are at
/// least two of them (one name alone is shared by too many).
fn name_key(name: &str) -> Option<String> {
    if name.contains('@') {
        return None;
    }
    let words: Vec<String> = skeleton(name)
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| w.chars().count() >= 2)
        .map(str::to_string)
        .collect();
    (words.len() >= 2).then(|| words.join(" "))
}

fn verdict(mut signs: Vec<Sign>) -> Option<Verdict> {
    signs.dedup();
    let level = signs
        .iter()
        .filter_map(Sign::level)
        .max_by_key(|l| *l == Level::Strong)?;
    signs.sort_by_key(|s| match s.level() {
        Some(Level::Strong) => 0,
        Some(Level::Quiet) => 1,
        None => 2,
    });
    Some(Verdict { level, signs })
}

/// How `org` resembles `known` (both organisational domains), if it does.
fn resembles(org: &str, known: &str) -> Option<Sign> {
    let (a, b) = (label(org), label(known));
    if b.chars().count() < SHORTEST_NAME {
        return None;
    }
    let sign = |make: fn(String, String) -> Sign| Some(make(org.to_string(), known.to_string()));
    if a == b {
        return sign(|domain, like| Sign::OtherEnding { domain, like });
    }
    let (sa, sb) = (skeleton(&a), skeleton(&b));
    let close = match sb.chars().count() {
        n if n >= 10 => 2,
        n if n >= 5 => 1,
        _ => 0,
    };
    if sa == sb || (close > 0 && distance(&sa, &sb) <= close) {
        return sign(|domain, like| Sign::LookAlike { domain, like });
    }
    let parts: Vec<&str> = sa.split('-').collect();
    if parts.len() > 1 && parts.contains(&sb.as_str())
        || sb.chars().count() >= 5 && (sa.starts_with(&sb) || sa.ends_with(&sb))
    {
        return sign(|domain, like| Sign::NameInDomain { domain, like });
    }
    None
}

struct Link {
    text: String,
    href: String,
}

fn links(message: &Input) -> Vec<Link> {
    message
        .blocks
        .iter()
        .filter(|b| b.quote == 0)
        .flat_map(|b| {
            b.spans.iter().filter_map(|s| {
                let href = s.link.as_ref()?;
                (href.starts_with("http://") || href.starts_with("https://")).then(|| Link {
                    text: b
                        .text
                        .get(s.range.clone())
                        .unwrap_or_default()
                        .trim()
                        .to_string(),
                    href: href.clone(),
                })
            })
        })
        .collect()
}

fn images<'a>(message: &'a Input) -> impl Iterator<Item = String> + 'a {
    message.blocks.iter().filter_map(|b| match &b.kind {
        Kind::Image { src, .. } if src.starts_with("http") => Some(src.clone()),
        _ => None,
    })
}

/// The destination a security gateway or redirect wraps, where it says it plainly; else the
/// link itself.
fn unwrapped(href: &str) -> Option<String> {
    let url = url::Url::parse(href).ok()?;
    let host = url.host_str()?.to_ascii_lowercase();
    let param = if host.ends_with("safelinks.protection.outlook.com") {
        "url"
    } else if host == "www.google.com" || host == "google.com" {
        if url.path() != "/url" {
            return Some(href.to_string());
        }
        "q"
    } else if host == "urldefense.proofpoint.com" || host == "l.facebook.com" {
        "u"
    } else if host == "linkprotect.cudasvc.com" {
        "a"
    } else {
        return Some(href.to_string());
    };
    url.query_pairs()
        .find(|(k, _)| k == param)
        .map(|(_, v)| v.into_owned())
        .filter(|v| v.starts_with("http"))
        .or_else(|| Some(href.to_string()))
}

/// The site a link's text shows and the other one it opens (organisational domains), when
/// its text is itself a web address and the link goes elsewhere: not to that site under
/// another ending, nor through a gateway `unwrapped` reads (`link_warning` also lets the
/// sender's own sites through).
pub fn link_mismatch(text: &str, href: &str) -> Option<(String, String)> {
    let href = unwrapped(href)?;
    let (shown, opens) = (shown_org(text)?, host_org(&href)?);
    // Not a redirect that names the shown site in its address: anyone can write that.
    (shown != opens && label(&shown) != label(&opens)).then_some((shown, opens))
}

/// The organisational domain a link's text shows, when the text is itself a web address.
fn shown_org(text: &str) -> Option<String> {
    let text = text.trim().trim_end_matches(['/', '.', ',', ')']);
    if text.contains(char::is_whitespace) || !text.contains('.') || text.contains('@') {
        return None;
    }
    let with_scheme = if text.contains("://") {
        text.to_string()
    } else {
        format!("https://{text}")
    };
    let url = url::Url::parse(&with_scheme).ok()?;
    // The text must be the address, not a word with a dot in it ("Inc."): a known ending.
    host_org(url.as_str())
}

fn host_org(href: &str) -> Option<String> {
    let url = url::Url::parse(href.trim()).ok()?;
    match url.host()? {
        url::Host::Domain(domain) => organisation(domain),
        _ => None,
    }
}

/// Whether `org` is a name under a suffix where anyone can make their own (`web.app`).
fn hosted(org: &str) -> bool {
    psl::suffix(org.as_bytes()).is_some_and(|s| s.typ() == Some(psl::Type::Private))
}

fn org_of(address: &str) -> Option<String> {
    let (_, domain) = address.trim().rsplit_once('@')?;
    organisation(domain.trim_end_matches('>'))
}

/// An organisational domain's name before its public suffix, in Unicode (`shop` for
/// `shop.co.uk`, `pаypal` for its `xn--` form).
fn label(org: &str) -> String {
    let unicode = url::quirks::domain_to_unicode(org);
    let suffix = psl::suffix(org.as_bytes())
        .map(|s| s.as_bytes().len())
        .unwrap_or(0);
    let ascii_label = &org[..org.len().saturating_sub(suffix + 1)];
    if !ascii_label.contains("xn--") {
        return ascii_label.to_string();
    }
    unicode.split('.').next().unwrap_or(ascii_label).to_string()
}

/// Text with letters that look alike made the same: accents off, Cyrillic and Greek
/// look-alikes, digits written for letters, `rn` for `m`.
fn skeleton(text: &str) -> String {
    let folded = crate::contacts::fold(text);
    let mapped: String = folded
        .chars()
        .map(|c| match c {
            'а' => 'a',
            'е' | 'ё' => 'e',
            'о' | 'ο' | '0' => 'o',
            'р' | 'ρ' => 'p',
            'с' | 'ϲ' => 'c',
            'х' | 'χ' => 'x',
            'у' => 'y',
            'і' | 'ı' | 'ι' | '1' | 'l' | '|' => 'l',
            'ѕ' => 's',
            'ј' => 'j',
            'ԁ' => 'd',
            'ν' => 'v',
            'κ' | 'к' => 'k',
            'т' | 'τ' => 't',
            'н' | 'η' => 'n',
            'м' => 'm',
            'в' | 'β' => 'b',
            '5' => 's',
            '3' => 'e',
            '\u{200b}'..='\u{200f}' | '\u{2060}' | '\u{feff}' => '\0',
            other => other,
        })
        .filter(|c| *c != '\0')
        .collect();
    mapped.replace("rn", "m").replace("vv", "w")
}

/// The words of a sender's name, as skeletons, with the whole name run together as one more
/// (`Pay Pal` and `PayPal` both give `paypal`).
fn words(name: &str) -> Vec<String> {
    let skeleton = skeleton(name);
    let mut words: Vec<String> = skeleton
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(str::to_string)
        .collect();
    let joined: String = words.concat();
    if words.len() > 1 {
        words.push(joined);
    }
    words
}

fn address_in(name: &str) -> Option<String> {
    name.split(|c: char| c.is_whitespace() || "<>()\"'[]".contains(c))
        .find(|w| w.contains('@') && w.contains('.'))
        .map(|w| w.to_lowercase())
}

const PROGRAMS: &[&str] = &[
    "exe", "scr", "com", "pif", "bat", "cmd", "js", "jse", "vbs", "vbe", "wsf", "hta", "lnk",
    "msi", "jar", "ps1", "iso", "img", "vhd", "app", "dmg", "pkg", "apk",
];
const PAGES: &[&str] = &["html", "htm", "shtml", "xhtml", "svg"];

fn extension(name: &str) -> Option<String> {
    let (_, ext) = name.trim().rsplit_once('.')?;
    Some(ext.to_ascii_lowercase())
}

/// A file named to pass for another kind: a right-to-left mark, or a program behind a
/// document's extension (`invoice.pdf.exe`).
fn tricky_file(name: &str) -> bool {
    if name.contains(['\u{202e}', '\u{202d}', '\u{2066}', '\u{2067}', '\u{2068}']) {
        return true;
    }
    let Some(ext) = extension(name) else {
        return false;
    };
    let stem = &name.trim()[..name.trim().len() - ext.len() - 1];
    PROGRAMS.contains(&ext.as_str()) && extension(stem).is_some_and(|inner| inner.len() <= 4)
}

fn risky_file(name: &str) -> bool {
    extension(name)
        .is_some_and(|ext| PROGRAMS.contains(&ext.as_str()) || PAGES.contains(&ext.as_str()))
}

/// Edit distance, by characters.
fn distance(a: &str, b: &str) -> usize {
    let b: Vec<char> = b.chars().collect();
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.chars().enumerate() {
        let mut previous = row[0];
        row[0] = i + 1;
        for (j, cb) in b.iter().enumerate() {
            let substitution = previous + usize::from(ca != *cb);
            previous = row[j + 1];
            row[j + 1] = substitution.min(row[j] + 1).min(row[j + 1] + 1);
        }
    }
    row[b.len()]
}

#[cfg(test)]
mod tests;
