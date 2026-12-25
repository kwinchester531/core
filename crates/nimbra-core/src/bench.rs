//! Made-up mail for the benchmarks of a large mailbox (`docs/benchmarks.md`), and how they
//! time things. The same every run: no clock but for "now", no randomness from the system.

use std::time::{Duration, Instant};

use crate::mail::{Message, Person, Summary};

/// How many messages the benchmarks' mailbox has: `NIMBRA_BENCH_MESSAGES`, else 100,000.
pub(crate) fn messages() -> usize {
    std::env::var("NIMBRA_BENCH_MESSAGES")
        .ok()
        .and_then(|n| n.parse().ok())
        .unwrap_or(100_000)
}

/// Runs `work` `runs` times, `before` (not timed) before each, and prints the median and
/// the longest.
pub(crate) fn timed<R>(
    name: &str,
    runs: usize,
    mut before: impl FnMut(),
    mut work: impl FnMut() -> R,
) -> Duration {
    let mut took: Vec<Duration> = (0..runs.max(1))
        .map(|_| {
            before();
            let started = Instant::now();
            std::hint::black_box(work());
            started.elapsed()
        })
        .collect();
    took.sort();
    let median = took[took.len() / 2];
    println!(
        "{name:<52} {:>10.2} ms   longest {:>10.2} ms",
        median.as_secs_f64() * 1000.0,
        took[took.len() - 1].as_secs_f64() * 1000.0
    );
    median
}

/// The memory the process has to itself, in MB (Linux; 0 elsewhere).
pub(crate) fn memory_mb() -> f64 {
    let status = std::fs::read_to_string("/proc/self/status").unwrap_or_default();
    status
        .lines()
        .find_map(|line| line.strip_prefix("RssAnon:"))
        .and_then(|kb| kb.trim().trim_end_matches(" kB").trim().parse::<f64>().ok())
        .map_or(0.0, |kb| kb / 1024.0)
}

/// SplitMix64.
pub(crate) struct Rng(u64);

impl Rng {
    pub(crate) fn new(seed: u64) -> Self {
        Rng(seed)
    }

    pub(crate) fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    pub(crate) fn below(&mut self, n: usize) -> usize {
        (self.next() % n.max(1) as u64) as usize
    }

    /// Below `n`, the small ones far more often, as words are in text.
    fn rarely(&mut self, n: usize) -> usize {
        let unit = (self.next() >> 11) as f64 / (1u64 << 53) as f64;
        ((n as f64).powf(unit) as usize)
            .saturating_sub(1)
            .min(n - 1)
    }
}

const COMMON: &[&str] = &[
    "the", "to", "and", "your", "you", "for", "of", "a", "in", "is", "on", "this", "with", "we",
    "have", "meeting", "invoice", "please", "order", "report", "from", "team", "update", "project",
    "account", "thanks", "week", "new", "today", "review",
];

/// The `n`th word of the made-up language: a few English ones, then syllables.
fn word(n: usize) -> String {
    if let Some(word) = COMMON.get(n) {
        return (*word).to_string();
    }
    const HEADS: &[&str] = &[
        "ba", "co", "di", "fa", "ge", "hu", "ji", "ka", "lo", "me", "ni", "po", "qui", "ra", "su",
        "te", "vo", "wi", "xe", "zu",
    ];
    let (mut n, mut word) = (n, String::new());
    while n > 0 {
        word.push_str(HEADS[n % HEADS.len()]);
        n /= HEADS.len();
    }
    word.push('n');
    word
}

pub(crate) fn text(rng: &mut Rng, words: usize) -> String {
    let mut text = String::with_capacity(words * 6);
    for n in 0..words {
        if n > 0 {
            text.push(' ');
        }
        text.push_str(&word(rng.rarely(30_000)));
    }
    text
}

/// One of the few thousand people who write here, some far more than others.
pub(crate) fn person(rng: &mut Rng) -> Person {
    let n = rng.rarely(4_000);
    Person {
        name: format!("{} {}", word(40 + n), word(900 + n * 3)),
        address: format!("{}.{n}@{}.example.com", word(40 + n), word(60 + n % 400)),
    }
}

/// The labels (folders) of the account besides the inbox.
pub(crate) const LABELS: usize = 40;

/// The labels of thread `n`: most archived in a folder, a tenth in the inbox, some sent.
pub(crate) fn labels(rng: &mut Rng, n: usize) -> Vec<String> {
    let mut labels = Vec::new();
    match rng.below(100) {
        0..30 => labels.push("INBOX".to_string()),
        30..90 => labels.push(format!("Label_{}", rng.rarely(LABELS))),
        _ => {}
    }
    if rng.below(100) < 12 {
        labels.push("SENT".into());
    }
    if rng.below(100) < 3 {
        labels.push("STARRED".into());
    }
    if n < 40 || rng.below(100) < 4 {
        labels.push("UNREAD".into());
    }
    labels
}

/// A thread's row: thread `n` of `total`, the newest first, over eight years.
pub(crate) fn thread(n: usize, total: usize, now_ms: i64) -> Summary {
    let mut rng = Rng::new(n as u64);
    let labels = labels(&mut rng, n);
    // One message in half of them, up to a dozen in a few: 1.7 on average.
    let count = match rng.below(100) {
        0..62 => 1,
        62..85 => 2,
        85..95 => 3,
        95..99 => 5,
        _ => 12,
    };
    let people: Vec<Person> = (0..count).map(|_| person(&mut rng)).collect();
    let latest = people.last().expect("a message at least");
    let span = 8 * 365 * 24 * 60 * 60 * 1000i64;
    let at = now_ms - span / total.max(1) as i64 * n as i64 - 60_000;
    Summary {
        id: format!("{:016x}", Rng::new(n as u64 ^ 0xABCD).next()),
        sender: latest.name.clone(),
        sender_address: latest.address.clone(),
        brand_domain: None,
        authenticity: Default::default(),
        subject: text(&mut rng, 7),
        snippet: text(&mut rng, 22),
        timestamp_ms: at,
        received_ms: Some(at),
        message_count: count,
        unread: labels.iter().any(|l| l == "UNREAD"),
        starred: labels.iter().any(|l| l == "STARRED"),
        message_labels: vec![labels.clone(); count],
        labels,
        senders: people.iter().map(|p| p.address.clone()).collect(),
        message_ids: (0..count)
            .map(|m| format!("<{n}.{m}@example.com>"))
            .collect(),
        has_attachments: Some(rng.below(10) == 0),
        has_invite: Some(false),
        people: Vec::new(),
        shapes: Vec::new(),
    }
}

/// The messages of a thread, oldest first: a third plain text, the rest HTML of 5 to 60 KB,
/// as newsletters and notices are.
pub(crate) fn messages_of(summary: &Summary) -> Vec<Message> {
    let mut rng = Rng::new(summary.timestamp_ms as u64);
    (0..summary.message_count)
        .map(|m| {
            let address = summary.senders[m].clone();
            let sender = address.split('@').next().unwrap_or_default().to_string();
            let words = 60 + rng.rarely(600);
            let body = text(&mut rng, words);
            let html = (rng.below(3) > 0).then(|| {
                let cells = 6 + rng.rarely(60);
                let mut html = String::from("<html><body><table width=\"600\">");
                for part in body.split_inclusive(' ').collect::<Vec<_>>().chunks(12) {
                    html.push_str("<tr><td style=\"padding:12px 24px;font-family:Helvetica,Arial,sans-serif;font-size:14px;line-height:20px;color:#333333\"><p>");
                    html.extend(part.iter().copied());
                    html.push_str("</p></td></tr>");
                }
                for n in 0..cells {
                    html.push_str(&format!(
                        "<tr><td align=\"center\" bgcolor=\"#f4f4f4\" style=\"border-collapse:collapse;border:0;margin:0;padding:0 18px 18px 18px;mso-table-lspace:0pt;mso-table-rspace:0pt\"><a href=\"https://click.example.com/{:016x}{:016x}{:016x}\" style=\"text-decoration:none\"><img src=\"https://img.example.com/{n}.png\" width=\"300\" height=\"120\" alt=\"\"></a></td></tr>",
                        rng.next(), rng.next(), rng.next()
                    ));
                }
                html.push_str("</table></body></html>");
                html
            });
            let from = Person {
                name: sender.clone(),
                address: address.clone(),
            };
            Message {
                key: format!("{}-{m}", summary.id),
                from,
                to: vec![Person {
                    name: String::new(),
                    address: "me@example.com".into(),
                }],
                cc: Vec::new(),
                bcc: Vec::new(),
                reply_to: None,
                attachments: Vec::new(),
                unsubscribe: None,
                one_click: false,
                address,
                message_id: summary.message_ids[m].clone(),
                references: Vec::new(),
                others: Vec::new(),
                delivered_to: Vec::new(),
                sender,
                snippet: summary.snippet.clone(),
                timestamp_ms: summary.timestamp_ms
                    - (summary.message_count - 1 - m) as i64 * 3_600_000,
                blocks: match &html {
                    Some(html) => crate::rich::from_html(html),
                    None => crate::rich::from_text(vec![body]),
                },
                html,
                authenticity: Default::default(),
                own_copy: false,
                draft: false,
                unread: false,
                bin: None,
                security: Default::default(),
                protected_subject: None,
            }
        })
        .collect()
}
