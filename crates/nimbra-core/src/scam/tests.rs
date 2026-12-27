use super::*;
use crate::rich::Span;

/// A message's parts, owned, for `Input`.
#[derive(Default)]
struct Mail {
    from: Person,
    reply_to: Option<Person>,
    files: Vec<Attachment>,
    unsubscribe: Option<String>,
    authenticity: Authenticity,
    signers: Vec<String>,
    enforced: bool,
    proof: Proof,
    on_list: bool,
    subject: String,
    html: Option<String>,
    blocks: Vec<Block>,
    answered: bool,
}

impl Mail {
    fn from(name: &str, address: &str) -> Self {
        Mail {
            from: Person {
                name: name.into(),
                address: address.into(),
            },
            authenticity: Authenticity::Pass,
            ..Mail::default()
        }
    }

    fn link(mut self, text: &str, href: &str) -> Self {
        self.blocks.push(Block {
            kind: Kind::Paragraph,
            quote: 0,
            text: text.into(),
            spans: vec![Span {
                range: 0..text.len(),
                bold: false,
                italic: false,
                code: false,
                link: Some(href.into()),
            }],
        });
        self
    }

    fn image(mut self, src: &str) -> Self {
        self.blocks.push(Block {
            kind: Kind::Image {
                src: src.into(),
                alt: String::new(),
                width: None,
                height: None,
            },
            quote: 0,
            text: String::new(),
            spans: Vec::new(),
        });
        self
    }

    fn file(mut self, name: &str) -> Self {
        self.files.push(Attachment {
            message_id: String::new(),
            attachment_id: String::new(),
            name: name.into(),
            mime: String::new(),
            size: 0,
            rfc_message_id: None,
        });
        self
    }

    /// Its HTML, from a sender the provider proved.
    fn page(mut self, html: &str) -> Self {
        self.html = Some(html.into());
        self.proof = Proof::Sender;
        self
    }

    fn subject(mut self, subject: &str) -> Self {
        self.subject = subject.into();
        self
    }

    /// As its provider judged it, without DMARC's word.
    fn proven(mut self, proof: Proof) -> Self {
        self.proof = proof;
        self.authenticity = Authenticity::Unknown;
        self
    }

    fn check(&self, senders: &Senders) -> Option<Verdict> {
        check(
            &Input {
                from: &self.from,
                reply_to: self.reply_to.as_ref(),
                attachments: &self.files,
                unsubscribe: self.unsubscribe.as_deref(),
                authenticity: self.authenticity,
                signers: &self.signers,
                enforced: self.enforced,
                proof: self.proof,
                on_list: self.on_list,
                subject: &self.subject,
                html: self.html.as_deref(),
                blocks: &self.blocks,
                own_copy: false,
                draft: false,
                answered: self.answered,
            },
            senders,
        )
    }
}

const DAY: i64 = DAY_MS;

/// Senders with genuine mail from each address on days 0, 10 and 20.
fn knowing(addresses: &[&str]) -> Senders {
    let mut senders = Senders::default();
    for address in addresses {
        for day in [0, 10, 20] {
            senders.heard(address, day * DAY);
        }
    }
    senders
}

fn level(verdict: Option<Verdict>) -> Option<Level> {
    verdict.map(|v| v.level)
}

fn has(verdict: &Option<Verdict>, pick: fn(&Sign) -> bool) -> bool {
    verdict.as_ref().is_some_and(|v| v.signs.iter().any(pick))
}

#[test]
fn a_fake_that_borrows_the_real_sites_links_is_named_as_claiming_it() {
    let fake = Mail::from("Shopify", "no-reply@verify-shopify.com")
        .link("Help", "https://help.shopify.com/")
        .link("Verify", "https://verify-shopify.com/login");
    let verdict = fake.check(&knowing(&["store@shopify.com"]));
    assert!(has(
        &verdict,
        |s| matches!(s, Sign::ClaimsCompany { site, .. } if site == "shopify.com")
    ));
}

#[test]
fn one_letter_off_or_look_alike_letters_is_strong() {
    let senders = knowing(&["service@paypal.com"]);
    for address in [
        "service@paypa1.com",
        "service@paypall.com",
        "service@xn--pypal-4ve.com",
    ] {
        let verdict = Mail::from("PayPal", address).check(&senders);
        assert_eq!(level(verdict.clone()), Some(Level::Strong), "{address}");
        assert!(
            has(&verdict, |s| matches!(s, Sign::LookAlike { .. })),
            "{address}"
        );
    }
    // The same name in look-alike letters needs nothing more; one letter off needs the
    // message to pass for the company (a real company can be one letter off another).
    let quiet_name = Mail::from("Service", "service@paypa1.com").check(&senders);
    assert_eq!(level(quiet_name), Some(Level::Strong));
    assert_eq!(
        Mail::from("Ample Foods", "hi@paypall.com").check(&senders),
        None
    );
    let logo =
        Mail::from("Service", "service@paypall.com").image("https://www.paypalobjects.com/x.png");
    assert_eq!(logo.check(&senders), None);
    let real_logo =
        Mail::from("Service", "service@paypall.com").image("https://www.paypal.com/logo.png");
    assert_eq!(level(real_logo.check(&senders)), Some(Level::Strong));
}

#[test]
fn familiar_mail_never_clears_a_look_alike() {
    let mut senders = knowing(&["service@paypal.com"]);
    for day in [0, 10, 20] {
        senders.heard("service@paypa1.com", day * DAY);
    }
    let verdict = Mail::from("PayPal", "service@paypa1.com").check(&senders);
    assert_eq!(level(verdict), Some(Level::Strong));
    senders.trust("service@paypa1.com");
    assert_eq!(
        Mail::from("PayPal", "service@paypa1.com").check(&senders),
        None
    );
}

#[test]
fn a_second_domain_signed_by_the_known_company_is_not_warned_about() {
    let senders = knowing(&["billing@acme.com"]);
    let mut real = Mail::from("Acme Billing", "billing@acme-invoices.com");
    real.signers = vec!["acme.com".into()];
    assert_eq!(real.check(&senders), None);
}

#[test]
fn a_few_quick_messages_dont_make_a_domain_familiar() {
    let mut senders = knowing(&["store@shopify.com"]);
    for day in [30, 31, 32, 33] {
        senders.heard("x@verify-shopify.com", day * DAY);
    }
    let verdict = Mail::from("Shopify", "x@verify-shopify.com").check(&senders);
    assert_eq!(level(verdict), Some(Level::Strong));
    for day in [40, 47] {
        senders.heard("x@verify-shopify.com", day * DAY);
    }
    let verdict = Mail::from("Shopify", "x@verify-shopify.com").check(&senders);
    assert_eq!(verdict, None, "familiar domains are compared as known");
}

#[test]
fn writing_to_a_domain_makes_it_known_at_once() {
    let mut senders = knowing(&["hi@acme.com"]);
    senders.wrote("jane@acme-partners.com");
    assert_eq!(
        Mail::from("Jane", "jane@acme-partners.com").check(&senders),
        None
    );
}

#[test]
fn trusting_a_sender_ends_the_warning() {
    let mut senders = knowing(&["store@shopify.com"]);
    let mail = Mail::from("Shopify", "news@shopify-login.com");
    assert!(mail.check(&senders).is_some());
    senders.trust("news@shopify-login.com");
    assert_eq!(mail.check(&senders), None);
}

#[test]
fn real_mail_from_a_report_is_not_warned_about() {
    let none = Senders::default();
    // Click tracking, a company's other link domain, a gateway.
    for (name, from, text, href) in [
        (
            "Radio Plus",
            "noreply@confirmations.radioplus.com",
            "radioplus.com",
            "https://www.radioplusmessages.com/x",
        ),
        (
            "Road Charge Program",
            "info@roadchargeprogram.com",
            "roadchargeprogram.com",
            "https://abc.r.us-east-1.awstrack.me/L0/x",
        ),
        (
            "",
            "orderstatus@bigstore.com",
            "www.bigstore.com",
            "https://click.email-messaging.com/x",
        ),
        (
            "Sam Rivera",
            "sam@lawfirm-example.com",
            "lawfirm-example.com",
            "https://url.emailprotection.link/?x",
        ),
    ] {
        assert_eq!(
            Mail::from(name, from).link(text, href).check(&none),
            None,
            "{from}"
        );
    }
    // The same company's address in the name.
    assert_eq!(
        Mail::from("no-reply@clinicpay.com", "no-reply@clinicpay-mail.com").check(&none),
        None
    );
    // Someone known by name, written for by a service or from a company address.
    let mut people = knowing(&["store@shopify.com"]);
    people.set_people([
        ("Robin Hale", "robin.hale@gmail.com"),
        ("Chris Doe", "cdoe@oldjob.com"),
    ]);
    assert_eq!(
        Mail::from("Robin Hale", "do-not-reply@tripplanner.com").check(&people),
        None
    );
    assert_eq!(
        Mail::from("Chris Doe", "chris@newstudio.net").check(&people),
        None
    );
    // A government's other ending, and a person via a signing service.
    let usps = knowing(&["x@usps.com"]);
    assert_eq!(
        Mail::from("USPS", "AddressChange@usps.gov")
            .image("https://www.usps.com/logo.png")
            .check(&usps),
        None
    );
    let docusign = Mail::from("Pat Lee via Docusign", "dse@docusign.net")
        .link("Review", "https://patlee-cpa.com/x");
    assert_eq!(docusign.check(&none), None);
}

#[test]
fn a_link_to_a_look_alike_of_its_text_is_strong_from_a_new_sender() {
    let mut senders = knowing(&["store@shopify.com"]);
    senders.set_own(&["me@myco.com".into()]);
    let fake = Mail::from("Account Desk", "desk@mail-center.net")
        .link("www.bigbank.com", "https://wwwbigbank.com/login");
    let verdict = fake.check(&senders);
    assert!(has(
        &verdict,
        |s| matches!(s, Sign::LinkLookAlike { opens, .. } if opens == "wwwbigbank.com")
    ));
    assert_eq!(level(verdict), Some(Level::Strong));
    // A typo in the signature of someone the user writes to: no banner, only the question
    // when it's clicked.
    senders.wrote("advisor@oldmail.net");
    let typo = Mail::from("Advisor", "advisor@oldmail.net")
        .link("www.bigbank.com", "https://wwwbigbank.com/");
    assert_eq!(typo.check(&senders), None);
    assert!(link_imitation("www.bigbank.com", "https://wwwbigbank.com/login", &[]).is_some());
    assert!(link_imitation("radioplus.com", "https://radioplusmessages.com/", &[]).is_none());
}

#[test]
fn tracking_links_of_the_sender_or_its_mail_service_are_fine() {
    let mut mail = Mail::from("Shop", "news@shop.com")
        .link("shop.com", "https://click.shop.com/t/123")
        .link("www.shop.com/sale", "https://links.mailservice.net/c/1")
        .link("Click here", "https://elsewhere.net/x")
        .link("shop.ca", "https://shop.com/ca");
    mail.signers = vec!["shop.com".into(), "mailservice.net".into()];
    assert_eq!(mail.check(&Senders::default()), None);
}

#[test]
fn security_gateways_are_looked_through() {
    let mail = Mail::from("Shop", "news@shop.com").link(
        "www.shop.com",
        "https://eur01.safelinks.protection.outlook.com/?url=https%3A%2F%2Fwww.shop.com%2F&data=x",
    );
    assert_eq!(mail.check(&Senders::default()), None);
}

#[test]
fn a_link_that_hides_a_number_address_is_strong() {
    let mail = Mail::from("IT", "it@example.com").link("Reset", "http://192.0.2.7/reset");
    assert_eq!(level(mail.check(&Senders::default())), Some(Level::Strong));
    // Written out for all to see, it hides nothing; from someone known, it's their server.
    let open = Mail::from("Lee", "lee@example.com")
        .link("http://192.0.2.7/files", "http://192.0.2.7/files");
    assert_eq!(open.check(&Senders::default()), None);
    assert_eq!(mail.check(&knowing(&["it@example.com"])), None);
}

#[test]
fn a_daily_sender_becomes_familiar_in_two_weeks() {
    let mut senders = Senders::default();
    for day in 0..15 {
        senders.heard("alerts@mybank.com", day * DAY);
    }
    assert!(senders.known("mybank.com"));
    let mut quick = Senders::default();
    for day in 0..5 {
        quick.heard("x@new-shop.com", day * DAY);
    }
    assert!(!quick.known("new-shop.com"));
    // Learnt newest first, as the history fill reads mail.
    let mut backwards = Senders::default();
    for day in (0..15).rev() {
        backwards.heard("alerts@mybank.com", day * DAY);
    }
    assert!(backwards.known("mybank.com"));
}

#[test]
fn a_reported_domain_never_becomes_familiar() {
    let mut senders = knowing(&["store@shopify.com"]);
    senders.report("x@verify-shopify.com");
    for day in [30, 40, 50, 60] {
        senders.heard("x@verify-shopify.com", day * DAY);
    }
    assert!(!senders.known("verify-shopify.com"));
}

#[test]
fn a_person_who_shares_a_companys_name_is_not_that_company() {
    let senders = knowing(&["alerts@chase.com", "service@paypal.com"]);
    for (name, address) in [
        ("Mark Chase", "mark.chase@gmail.com"),
        ("Chase Miller", "chase@smallstudio.com"),
    ] {
        assert_eq!(Mail::from(name, address).check(&senders), None, "{name}");
    }
    for name in [
        "Chase",
        "Chase Bank",
        "CHASE Customer Service",
        "Pay Pal Security Team",
    ] {
        let verdict = Mail::from(name, "help.desk.2026@gmail.com").check(&senders);
        assert_eq!(level(verdict), Some(Level::Quiet), "{name}");
    }
}

#[test]
fn the_users_own_provider_is_passed_for_as_a_company_is() {
    let mut senders = Senders::default();
    senders.set_own(&["me@gmail.com".into()]);
    let verdict = Mail::from("Gmail Team", "alert@gmail-security.net").check(&senders);
    assert!(has(
        &verdict,
        |s| matches!(s, Sign::NameInDomain { like, .. } if like == "gmail.com")
    ));
}

#[test]
fn replies_elsewhere_alone_never_warn_but_are_told() {
    let mut mail = Mail::from("Jane Park", "jane@acme.com");
    mail.reply_to = Some(Person {
        name: String::new(),
        address: "jane.acme.finance@gmail.com".into(),
    });
    assert_eq!(mail.check(&knowing(&["jane@acme.com"])), None);
    let mail = mail.link("www.globex.com", "https://g1obex.com/x");
    let verdict = mail.check(&Senders::default());
    assert!(has(&verdict, |s| matches!(
        s,
        Sign::RepliesElsewhere { .. }
    )));
}

#[test]
fn a_brand_new_sender_with_nothing_else_is_no_warning() {
    let mail = Mail::from("Corner Bakery", "hello@cornerbakery.com")
        .link("Order", "https://cornerbakery.com/order");
    assert_eq!(mail.check(&knowing(&["store@shopify.com"])), None);
}

#[test]
fn short_names_are_not_compared() {
    let senders = knowing(&["a@hp.com", "b@ups.com"]);
    assert_eq!(
        Mail::from("UPS", "x@ups-tracking.com").check(&senders),
        None
    );
}

#[test]
fn a_company_name_without_a_readable_address_is_strong() {
    let senders = knowing(&["service@paypal.com"]);
    let verdict = Mail::from("PayPal", "").check(&senders);
    assert!(has(&verdict, |s| matches!(
        s,
        Sign::UnreadableSender { .. }
    )));
    assert_eq!(Mail::from("Mail Delivery System", "").check(&senders), None);
}

#[test]
fn signers_are_read_from_the_providers_own_results() {
    let results = "mx.google.com; dkim=pass header.i=@acme.com header.s=k1 header.d=mail.acme.com; dkim=fail header.d=evil.example; dmarc=pass header.from=acme-invoices.com";
    assert_eq!(
        crate::mail::signers(results, &crate::mail::Receiver::Gmail),
        vec!["acme.com".to_string()]
    );
}

/// Counts what the checks find in a folder of raw messages (`SCAM_CORPUS`), with no sender
/// history: `cargo test -p nimbra-core --lib corpus -- --ignored --nocapture`. `SCAM_KNOWN`
/// names domains the user knows. `SCAM_LEARN` instead teaches it every sender in the folder,
/// then takes each message as the first from its own: for a folder of honest mail, what a
/// new sender meets in a mailbox that knows everyone else. `SCAM_SHOW` prints what is found.
#[test]
#[ignore]
fn corpus() {
    let Ok(dir) = std::env::var("SCAM_CORPUS") else {
        return;
    };
    let set = |name: &str| std::env::var(name).is_ok();
    let receiver = crate::mail::Receiver::Imap(
        std::env::var("SCAM_RECEIVER").unwrap_or_else(|_| "outlook.com".into()),
    );
    let paths: Vec<_> = std::fs::read_dir(dir)
        .unwrap()
        .flatten()
        .map(|e| e.path())
        .collect();
    let threads = std::thread::available_parallelism().map_or(1, |n| n.get());
    let share = paths.len().div_ceil(threads).max(1);
    let messages: Vec<Message> = std::thread::scope(|scope| {
        let work: Vec<_> = paths
            .chunks(share)
            .map(|paths| {
                let receiver = &receiver;
                scope.spawn(move || {
                    let keys = crate::smime::Keys::default();
                    paths
                        .iter()
                        .filter_map(|path| std::fs::read(path).ok())
                        .filter_map(|raw| crate::mime::message(&raw, "k", receiver, &keys))
                        .collect::<Vec<_>>()
                })
            })
            .collect();
        work.into_iter().flat_map(|w| w.join().unwrap()).collect()
    });
    let mut senders = Senders::default();
    for org in std::env::var("SCAM_KNOWN").unwrap_or_default().split(',') {
        for day in [0, 10, 20] {
            senders.heard(&format!("x@{}", org.trim()), day * DAY);
        }
    }
    if set("SCAM_LEARN") {
        for m in &messages {
            for day in [0, 10, 20] {
                senders.heard(&m.from.address, day * DAY);
            }
        }
        senders.set_people(
            messages
                .iter()
                .map(|m| (m.from.name.as_str(), m.from.address.as_str())),
        );
    }
    let (mut strong, mut quiet) = (0, 0);
    let mut kinds: HashMap<String, usize> = HashMap::new();
    for message in &messages {
        let was = senders.estrange(&message.from.address);
        let found = check(&Input::of_message(message), &senders);
        senders.restore(was);
        let Some(v) = found else { continue };
        match v.level {
            Level::Strong => strong += 1,
            Level::Quiet => quiet += 1,
        }
        let first = serde_json::to_value(&v.signs[0]).unwrap();
        *kinds
            .entry(first["sign"].as_str().unwrap().to_string())
            .or_default() += 1;
        if set("SCAM_SHOW") {
            println!(
                "{:?} {} <{}> | {first}",
                v.level, message.from.name, message.from.address
            );
        }
    }
    let mut kinds: Vec<_> = kinds.into_iter().collect();
    kinds.sort_by_key(|(_, count)| std::cmp::Reverse(*count));
    println!(
        "total {} strong {strong} quiet {quiet} leading signs {kinds:?}",
        messages.len()
    );
}

#[test]
fn an_enforced_dmarc_failure_is_told_from_a_policy_that_only_watches() {
    use crate::mail::{Receiver, enforced};
    let gmail = Receiver::Gmail;
    let from = "alerts@mybank.com";
    let says =
        |policy: &str| format!("mx.google.com; dmarc=fail ({policy}) header.from=mybank.com");
    assert!(enforced(
        &says("p=REJECT sp=REJECT dis=REJECT"),
        from,
        &gmail
    ));
    assert!(enforced(
        &says("p=QUARANTINE sp=NONE dis=QUARANTINE"),
        from,
        &gmail
    ));
    assert!(!enforced(&says("p=NONE sp=REJECT dis=NONE"), from, &gmail));
    assert!(!enforced(
        "mx.google.com; dmarc=pass (p=REJECT) header.from=mybank.com",
        from,
        &gmail
    ));
    let outlook = Receiver::Imap("outlook.office365.com".into());
    let microsoft = |action: &str| {
        format!(
            "spf=fail smtp.mailfrom=mybank.com; dmarc=fail action={action} header.from=mybank.com;compauth=fail reason=000"
        )
    };
    assert!(enforced(&microsoft("oreject"), from, &outlook));
    assert!(enforced(&microsoft("quarantine"), from, &outlook));
    assert!(!enforced(&microsoft("none"), from, &outlook));
}

#[test]
fn a_reply_that_goes_somewhere_new_is_told() {
    let mut senders = knowing(&["jane@acme.com", "store@shopify.com"]);
    senders.set_people([("Jane Park", "jane@acme.com")]);
    let input = |m: &Mail| -> Option<String> {
        replies_elsewhere(
            &Input {
                from: &m.from,
                reply_to: m.reply_to.as_ref(),
                attachments: &[],
                unsubscribe: m.unsubscribe.as_deref(),
                authenticity: m.authenticity,
                signers: &[],
                enforced: false,
                proof: Proof::Unread,
                on_list: false,
                subject: "",
                html: None,
                blocks: &[],
                own_copy: false,
                draft: false,
                answered: false,
            },
            &senders,
        )
    };
    let mut mail = Mail::from("Jane Park", "jane@acme.com");
    let to = |address: &str| {
        Some(Person {
            name: String::new(),
            address: address.into(),
        })
    };
    mail.reply_to = to("jane.acme.finance@gmail.com");
    assert_eq!(input(&mail).as_deref(), Some("jane.acme.finance@gmail.com"));
    mail.reply_to = to("billing@acme.com");
    assert_eq!(input(&mail), None);
    mail.reply_to = to("help@shopify.com");
    assert_eq!(input(&mail), None);
    mail.reply_to = to("x@gmail.com");
    mail.unsubscribe = Some("https://acme.com/u".into());
    assert_eq!(input(&mail), None);
}

#[test]
fn the_report_over_an_empty_store_finds_nothing() {
    let db = crate::mailstore::MailStore::temp();
    let views = [crate::mail::View::Inbox, crate::mail::View::Done];
    let report = report(&db, &Senders::default(), &[], &views, 100).unwrap();
    assert_eq!((report.checked, report.found.len()), (0, 0));
}

#[test]
fn answered_finds_the_users_message_to_the_sender() {
    let mine = Header {
        to: vec![Person {
            name: String::new(),
            address: "Partner@Webmail.example".into(),
        }],
        ..Header::default()
    };
    assert!(answered("partner@webmail.example", [&mine]));
    assert!(!answered("other@webmail.example", [&mine]));
    assert!(!answered("", [&mine]));
}

const FROM_WEB: &str = "https://www.shopify.com/logo.png";

#[test]
fn a_known_companys_name_joined_to_a_sign_in_word_is_strong() {
    let senders = knowing(&["store@shopify.com"]);
    for domain in [
        "verify-shopify.com",
        "shopify-login.net",
        "shopifyverify.com",
        "shopify-account-recovery.com",
        "verificar-shopify.com",
    ] {
        let fake = Mail::from("Shopify", &format!("no-reply@{domain}"))
            .link("Verify payouts", &format!("https://{domain}/login"));
        let verdict = fake.check(&senders);
        assert_eq!(level(verdict.clone()), Some(Level::Strong), "{domain}");
        assert!(has(
            &verdict,
            |s| matches!(s, Sign::NameInDomain { like, .. } if like == "shopify.com")
        ));
        assert!(has(&verdict, |s| matches!(s, Sign::FirstFromDomain { .. })));
    }
    // An office some companies do run a domain for is told in one line; the ways companies
    // name their second domains are nothing.
    let level_of =
        |domain: &str| level(Mail::from("Shopify", &format!("no-reply@{domain}")).check(&senders));
    assert_eq!(level_of("shopify-support.com"), Some(Level::Quiet));
    for domain in [
        "shopifyemail.com",
        "shopify-news.com",
        "shopify-confirmations.com",
    ] {
        assert_eq!(level_of(domain), None, "{domain}");
    }
}

#[test]
fn a_button_to_a_disguised_site_is_strong_whatever_its_text() {
    let senders = knowing(&["store@shopify.com", "service@paypal.com"]);
    for href in [
        "https://verify-shopify.com/x",
        "https://paypa1.com/x",
        "https://paypal-login.web.app/",
    ] {
        let mail = Mail::from("Account Team", "team@mail-center.net").link("Continue", href);
        let verdict = mail.check(&senders);
        assert_eq!(level(verdict.clone()), Some(Level::Strong), "{href}");
        assert!(has(&verdict, |s| matches!(s, Sign::OpensLookAlike { .. })));
    }
    // From someone the user knows it is theirs to link to.
    let mail =
        Mail::from("Shopify", "store@shopify.com").link("Sign in", "https://shopify-login.com/");
    assert_eq!(mail.check(&senders), None);
}

#[test]
fn a_company_named_with_only_a_page_anyone_can_make_warns() {
    let mail = Mail::from("Charles Schwab", "postmaster@roadsoft.nl")
        .link("Download statement", "https://stat-94261.web.app/statement")
        .link("Unsubscribe", "https://click.mail.schwab.com/?qs=1");
    let verdict = mail.check(&Senders::default());
    assert_eq!(level(verdict.clone()), Some(Level::Quiet));
    assert!(has(
        &verdict,
        |s| matches!(s, Sign::HostedPage { site, .. } if site == "schwab.com")
    ));
    let known = knowing(&["alerts@schwab.com"]);
    assert_eq!(level(mail.check(&known)), Some(Level::Strong));
}

#[test]
fn a_company_that_writes_from_its_domain_is_told_from_a_personal_mailbox() {
    let mut senders = knowing(&["service@paypal.com"]);
    let verdict = Mail::from("PayPal Support", "help.desk2026@gmail.com").check(&senders);
    assert_eq!(level(verdict.clone()), Some(Level::Quiet));
    assert!(has(&verdict, |s| matches!(s, Sign::PersonalMailbox { .. })));
    // A small company the user wrote to may have nothing else, and their own is no stranger.
    senders.wrote("orders@acmerentals.com");
    senders.set_own(&["me@myco.com".into()]);
    for (name, address) in [
        ("Ana Lima", "ana@gmail.com"),
        ("Acme Rentals", "rentals.office@gmail.com"),
        ("myco", "myco@163.com"),
        ("PayPal", "paypal@163.com"),
    ] {
        assert_eq!(Mail::from(name, address).check(&senders), None, "{name}");
    }
}

#[test]
fn a_mailbox_heard_from_for_weeks_or_answered_is_no_stranger() {
    let senders = knowing(&["orders@globex.com"]);
    let mut mail = Mail::from("Globex", "sales.east@163.com");
    assert!(mail.check(&senders).is_some());
    let mut heard = senders.clone();
    for day in [0, 10, 20] {
        heard.heard("sales.east@163.com", day * DAY);
    }
    assert_eq!(mail.check(&heard), None);
    heard.report("sales.east@163.com");
    heard.heard("sales.east@163.com", 30 * DAY);
    assert!(mail.check(&heard).is_some());
    mail.answered = true;
    assert_eq!(mail.check(&senders), None);
}

#[test]
fn an_address_borrowed_for_a_name_is_told_from_a_second_mailbox() {
    let senders = knowing(&["security@mybank.com"]);
    let borrowed = Mail::from("security@mybank.com", "xj2281@outlook.com");
    assert_eq!(level(borrowed.check(&senders)), Some(Level::Strong));
    assert_eq!(
        level(borrowed.check(&Senders::default())),
        Some(Level::Quiet)
    );
    for (name, address) in [
        ("ana@example.com", "ana@example.com"),
        ("ana.lima@mybank.com", "analima88@gmail.com"),
        ("info@acmerentals.com", "acmerentals.office@gmail.com"),
        ("smith@yahoo.com", "kevin@gmail.com"),
        // A service writing for someone.
        ("jane@mybank.com", "share@fileservice.com"),
    ] {
        assert_eq!(Mail::from(name, address).check(&senders), None, "{name}");
    }
}

#[test]
fn someone_you_write_to_from_a_mailbox_that_isnt_like_them_is_quiet() {
    let mut senders = knowing(&["store@shopify.com"]);
    senders.set_people([
        ("Jane Park", "jane@acme.com"),
        ("Ana Lima", "ana.lima@gmail.com"),
        ("Max Oduya", "skylark@code-host.net"),
    ]);
    let verdict = Mail::from("Jane Park", "ceo.office2211@gmail.com").check(&senders);
    assert!(has(
        &verdict,
        |s| matches!(s, Sign::KnownName { usual, .. } if usual == "jane@acme.com")
    ));
    assert_eq!(level(verdict), Some(Level::Quiet));
    // Her own second mailbox, her usual address, and friends you write to.
    for (name, address) in [
        ("Jane Park", "janepark88@gmail.com"),
        ("Jane Park", "jane@acme.com"),
        ("Max Oduya", "skylark.home@gmail.com"),
        ("Ana Lima", "ana.lima@gmail.com"),
    ] {
        assert_eq!(Mail::from(name, address).check(&senders), None, "{address}");
    }
}

#[test]
fn programs_dressed_as_documents_are_strong() {
    let senders = knowing(&["hr@acme.com"]);
    let file = |from: &str, name: &str| level(Mail::from("", from).file(name).check(&senders));
    for name in ["invoice.pdf.exe", "photo\u{202e}gpj.exe", "scan.jpg.com"] {
        assert_eq!(file("hr@acme.com", name), Some(Level::Strong), "{name}");
    }
    for name in ["setup.exe", "invoice.pdf.html"] {
        assert_eq!(
            file("hi@new-vendor.com", name),
            Some(Level::Quiet),
            "{name}"
        );
        assert_eq!(file("hr@acme.com", name), None, "{name}");
    }
    // What honest strangers send: a page from a secure mail service, a logo, a name that
    // ends like a program's, one in a script written right to left.
    for name in [
        "securedoc.html",
        "logo.svg",
        "www.acme.com",
        "report v1.2.pdf",
        "\u{2067}\u{5d7}\u{5e9}\u{5d1}\u{2069}.pdf",
    ] {
        assert_eq!(file("hi@new-vendor.com", name), None, "{name}");
    }
}

#[test]
fn failed_checks_warn_under_an_enforced_policy_unless_someone_known_passed_it_on() {
    let none = Senders::default();
    let mut forged = Mail::from("Bank", "alerts@mybank.com");
    forged.authenticity = Authenticity::Fail;
    // p=none: lists and forwarding fail it every day; a reason, never a warning alone.
    assert_eq!(forged.check(&none), None);
    forged.enforced = true;
    assert_eq!(level(forged.check(&none)), Some(Level::Strong));
    // An unsubscribe link, which anyone can add, doesn't excuse it.
    forged.unsubscribe = Some("https://mybank.com/u".into());
    assert_eq!(level(forged.check(&none)), Some(Level::Strong));
    // Signed anew by a list: one line; by one the user gets mail from, nothing.
    forged.signers = vec!["lists-host.org".into()];
    assert_eq!(level(forged.check(&none)), Some(Level::Quiet));
    assert_eq!(forged.check(&knowing(&["x@lists-host.org"])), None);
}

#[test]
fn a_disagreement_counts_in_mail_that_failed_its_checks() {
    let senders = knowing(&["store@shopify.com"]);
    let mut mail = Mail::from("Shopify", "billing@random-mailer.net");
    assert_eq!(mail.check(&senders), None);
    mail.authenticity = Authenticity::Fail;
    let verdict = mail.check(&senders);
    assert_eq!(level(verdict.clone()), Some(Level::Quiet));
    assert!(has(&verdict, |s| matches!(s, Sign::ClaimsCompany { .. })));
}

/// What honest senders do every day, each from someone the user never heard from, about
/// companies and people they know. None of it may warn.
#[test]
fn honest_strangers_are_never_warned_about() {
    let mut senders = knowing(&[
        "store@shopify.com",
        "x@amazon.com",
        "x@facebook.com",
        "x@paypal.com",
        "hello@harborgrill.com",
        "info@campco.com",
        "x@stripe.com",
        "x@modern.com",
        "x@acme.com",
    ]);
    senders.set_own(&["me@myco.com".into(), "me@gmail.com".into()]);
    senders.set_people([
        ("Jane Park", "jane@acme.com"),
        ("Sam Rivera", "sam@acme.com"),
    ]);
    let mut trip = Mail::from("Camp Co", "notifications@eventplatform.com");
    trip.reply_to = Some(Person {
        name: String::new(),
        address: "info@campco.com".into(),
    });
    let mut list = Mail::from("Jane Park", "jane@acme.com");
    list.authenticity = Authenticity::Fail;
    let honest = [
        (
            "a receipt from a till company",
            Mail::from("Harbor Grill", "no-reply@receiptsvc.com")
                .link("View receipt", "https://receiptsvc.com/r/1"),
        ),
        (
            "a receipt with the shop's own link",
            Mail::from("Harbor Grill", "no-reply@receiptsvc.com")
                .link("harborgrill.com", "https://track.receiptsvc.com/r/1"),
        ),
        ("a booking service", trip),
        (
            "a newsletter through click tracking",
            Mail::from("Shopify", "news@mailer-one.com")
                .link(
                    "www.shopify.com/sale",
                    "https://u123.ct.trackingservice.net/x",
                )
                .image(FROM_WEB),
        ),
        (
            "a company's mailing domain",
            Mail::from("Shopify", "hi@shopifyemail.com").link("Open", "https://shopify.com/"),
        ),
        (
            "a company's other domain",
            Mail::from("Facebook", "security@facebookmail.com")
                .link("Review", "https://www.facebook.com/x"),
        ),
        (
            "a company in another country",
            Mail::from("Amazon", "bestellung@amazon.de")
                .link("Bestellung", "https://www.amazon.de/x"),
        ),
        (
            "a shop on a shop service",
            Mail::from("Harbor Grill", "store+12@shopservice.com")
                .link("Visit", "https://harborgrill.com/")
                .link("Order", "https://harborgrill.myshopify.com/orders/1"),
        ),
        (
            "a file kept on a storage service",
            Mail::from("Harbor Grill", "no-reply@receiptsvc.com")
                .link("Receipt", "https://receiptsvc.com/r/1")
                .link("PDF", "https://receipts.s3.amazonaws.com/1.pdf"),
        ),
        (
            "a small business at a webmail address",
            Mail::from("Oak Rentals", "oakrentals@gmail.com")
                .link("oakrentals.com", "https://oakrentals.com/"),
        ),
        (
            "someone's second mailbox",
            Mail::from("Jane Park", "j.park.home@gmail.com"),
        ),
        (
            "someone's new job",
            Mail::from("Sam Rivera", "sam@newstudio.net"),
        ),
        (
            "a namesake at a company",
            Mail::from("Jane Park", "jpark@university.edu"),
        ),
        (
            "a shared file",
            Mail::from("jane@acme.com (via File Service)", "share@fileservice.com"),
        ),
        (
            "a signing service",
            Mail::from("Jane Park via Signing", "sign@signing.net")
                .link("Review", "https://signing.net/x"),
        ),
        (
            "a device on the user's own network",
            Mail::from("NAS", "nas@home-server.net").link("Open", "http://192.168.1.20:5000/"),
        ),
        (
            "a secure message",
            Mail::from("Acme Clinic", "secure@clinicmail.com").file("securedoc.html"),
        ),
        (
            "a company with a near name",
            Mail::from("Stripo", "hi@stripo.email").link("Pay with Stripe", "https://stripe.com/"),
        ),
        (
            "a slip in one's own signature",
            Mail::from("Lee Chan", "lee@bigbank.com")
                .link("www.bigbank.com", "https://wwwbigbank.com/"),
        ),
        ("a post through a list that breaks the checks", list),
        (
            "a person named like a company",
            Mail::from("Paige Amazon", "paige@writer.net"),
        ),
        (
            "a shop whose links all go through a mail service",
            Mail::from("Oak Rentals", "hello@oakrentals.com")
                .page(r#"<a href="https://click.mailservice.net/1"><img src="https://img.mailservice.net/1.png"></a>"#),
        ),
        (
            "a letter whose checks a company's mail filter broke",
            Mail::from("Lee Chan", "lee.chan@smallcharity.org")
                .page(r#"<p>Hello, the form is at <a href="https://forms.formservice.com/9">this page</a>.</p>"#)
                .proven(Proof::Nothing),
        ),
        (
            "a newsletter with a long hidden preview line",
            Mail::from("Oak Rentals", "hello@oakrentals.com")
                .page(&format!(
                    r#"<div style="display:none">{}</div><p>Oak Rentals news</p>"#,
                    "a look at this month in our shop ".repeat(20)
                )),
        ),
        (
            "a scanner in the office",
            Mail::from("Scanner", "scan@printer.local")
                .page("<p>Scan attached</p>")
                .file("scan.pdf")
                .proven(Proof::Nothing),
        ),
        (
            "a name in two scripts",
            Mail::from("ГЛАВCLUB", "news@glavclub.com").subject("Концерт в CLUB"),
        ),
        (
            "a colleague at the user's company",
            Mail::from("Myco IT", "it@myco.com")
                .subject("Your mailbox is almost full")
                .link("Help", "https://helpservice.net/")
                .proven(Proof::Nothing),
        ),
        (
            "a sign-in mail that greets by address, from a service that is proven",
            Mail::from("Paper App", "no-reply@paperapp.com")
                .subject("Log in to Paper App")
                .page(r#"<p>Hi me@myco.com,</p><a href="https://paperapp.com/in">Log in</a>"#),
        ),
        ("a service writing for a company it names", {
            let mut mail = Mail::from("Oak | OakRentals", "notices@qzlorem.com")
                .page(&poster("trips-7731.net"));
            mail.reply_to = Some(Person {
                name: String::new(),
                address: "info@oakrentals.com".into(),
            });
            mail
        }),
        (
            "a company named by the words its site is the initials of",
            Mail::from("", "cdr@qzlorem.com")
                .subject("Payment options with Oak Homes 4 Rent")
                .page(&poster("oh4r.com")),
        ),
        (
            "a company whose site adds a word to its name",
            Mail::from("Tickets | OakRentals", "notices@qzlorem.com")
                .page(&poster("oakrentals-app.com")),
        ),
        (
            "a sender without a name, whose address says who it is",
            Mail::from("", "oakrentals.reply@qzlorem.com")
                .subject("OakRentals: a home for you")
                .page(&poster("tk7731.net")),
        ),
        (
            "links that only a mail service counts",
            Mail::from("Amy", "amy@qzlorem.com").page(&poster("u1.ct.sendgrid.net")),
        ),
        (
            "a link that opens no site",
            Mail::from("", "mt@qzlorem.com").page(&poster("c")),
        ),
        ("a message passed on", {
            let mut mail = Mail::from("", "mt@qzlorem.com").page(&poster("tk7731.net"));
            for line in [
                "See below",
                "---------- Forwarded message ---------",
                "From: Sales <sales@tk7731.net>",
                "Subject: Offer",
            ] {
                mail = mail.link(line, "");
                mail.blocks.last_mut().unwrap().spans.clear();
            }
            mail.link("Offer", "https://tk7731.net/c")
        }),
        (
            "a government office, from a provider that wrote down no checks",
            Mail::from("", "office@qzlorem.gov")
                .page(&poster("tk7731.net"))
                .proven(Proof::Unread),
        ),
        (
            "a photo from a friend",
            Mail::from("Maya Lind", "maya.lind@smallhost.net")
                .page(r#"<img src="cid:1">"#)
                .proven(Proof::Nothing),
        ),
    ];
    for (what, mail) in honest {
        assert_eq!(mail.check(&senders), None, "{what}");
    }
}

#[test]
fn a_sender_estranged_is_judged_as_new_and_given_back() {
    let mut senders = knowing(&["store@shopify.com", "x@verify-shopify.com"]);
    senders.wrote("pal@gmail.com");
    senders.trust("x@verify-shopify.com");
    let mail = Mail::from("Shopify", "x@verify-shopify.com");
    assert_eq!(mail.check(&senders), None);
    let before = serde_json::to_value(&senders).unwrap();
    let was = senders.estrange("X@verify-shopify.com");
    assert_eq!(level(mail.check(&senders)), Some(Level::Strong));
    senders.restore(was);
    let was = senders.estrange("pal@gmail.com");
    assert!(!senders.wrote_personal.contains("pal@gmail.com"));
    senders.restore(was);
    assert_eq!(serde_json::to_value(&senders).unwrap(), before);
}

#[test]
fn a_provider_that_let_a_failure_through_is_believed() {
    use crate::mail::{Receiver, enforced};
    let from = "alerts@mybank.com";
    let gmail = "mx.google.com; dmarc=fail (p=REJECT sp=REJECT dis=NONE) header.from=mybank.com";
    assert!(!enforced(gmail, from, &Receiver::Gmail));
}

/// A picture to click on that opens `site`.
fn poster(site: &str) -> String {
    format!(
        r#"<p>Claim yours today</p><a href="https://{site}/c"><img src="https://{site}/a.png"></a>"#
    )
}

fn quiet(verdict: &Option<Verdict>, pick: fn(&Sign) -> bool) -> bool {
    level(verdict.clone()) == Some(Level::Quiet) && has(verdict, pick)
}

#[test]
fn a_page_that_never_says_who_sent_it_is_quiet() {
    let nameless = |mail: &Mail| {
        quiet(&mail.check(&Senders::default()), |s| {
            matches!(s, Sign::Nameless { .. })
        })
    };
    let mail = |html: &str| Mail::from("Autumn Prize", "info@qzlorem.com").page(html);
    let page = poster("tk7731.net");
    assert!(nameless(&mail(&page)));
    // Says so in its text, a link or a picture, or names the site it opens.
    for named in [
        "<p>Sent by Qzlorem</p>",
        r#"<a href="https://qzlorem.com/">Home</a>"#,
        r#"<img src="https://img.qzlorem.com/logo.png">"#,
        "<p>Continue at tk7731.net</p>",
    ] {
        assert!(!nameless(&mail(&format!("{page}{named}"))), "{named}");
    }
    // A mailing: many links, or one that can be left and that someone answers for.
    let links: String = (0..5)
        .map(|n| format!(r#"<a href="https://tk7731.net/{n}">Offer</a>"#))
        .collect();
    assert!(!nameless(&mail(&links)));
    let mut listed = mail(&page);
    listed.unsubscribe = Some("<https://tk7731.net/u>".into());
    assert!(!nameless(&listed));
    assert!(nameless(&listed.proven(Proof::Nothing)));
    // A person, a proven government office, and a sender the user knows.
    assert!(!nameless(
        &Mail::from("Lee Chan", "lee@qzlorem.com").page(&page)
    ));
    assert!(!nameless(
        &Mail::from("Notices", "info@qzlorem.gov").page(&page)
    ));
    assert_eq!(mail(&page).check(&knowing(&["info@qzlorem.com"])), None);
}

#[test]
fn a_wall_of_hidden_text_is_quiet() {
    let words = "lorem ipsum dolor amet ".repeat(700);
    let hidden = |html: &str| {
        let mail = Mail::from("Qzlorem", "info@qzlorem.com").page(html);
        quiet(&mail.check(&Senders::default()), |s| *s == Sign::HiddenText)
    };
    for style in [
        "display:none",
        "color:#fff",
        "font-size:0",
        "max-height:0;overflow:hidden",
        "opacity:0",
        "position:absolute;left:-9999px",
    ] {
        assert!(
            hidden(&format!(
                r#"<p>Hello</p><div style="{style}">{words}</div>"#
            )),
            "{style}"
        );
    }
    assert!(hidden(&format!(
        "<style>.x {{ display: none }}</style><p>Hello</p><div class=x>{words}</div>"
    )));
    // In plain sight, on a dark background, or on small screens only.
    for (sheet, style) in [
        ("", ""),
        ("", "background:#222;color:#fff"),
        ("@media (max-width: 600px) { .x { display: none } }", ""),
    ] {
        assert!(!hidden(&format!(
            r#"<style>{sheet}</style><div class="x" style="{style}">{words}</div>"#
        )));
    }
}

#[test]
fn an_address_no_mail_can_come_from_is_quiet() {
    let from = |address: &str, proof| {
        Mail::from("Prize Office", address)
            .page("<p>Prize Office</p>")
            .proven(proof)
            .check(&Senders::default())
    };
    for address in [
        "win@prize",
        "win@prize.notatld",
        "win@\u{1d429}\u{1d42b}\u{1d422}\u{1d433}\u{1d41e}.com",
        "win@\u{1f61e}\u{1f61e}.\u{1f61e}",
    ] {
        assert!(
            quiet(&from(address, Proof::Elsewhere), |s| matches!(
                s,
                Sign::ImpossibleAddress { .. }
            )),
            "{address}"
        );
    }
    for address in [
        "win@m\u{fc}nchen.de",
        "win@prize.example",
        "win@nas.home.arpa",
    ] {
        assert_eq!(from(address, Proof::Elsewhere), None, "{address}");
    }
    // A provider that wrote down no checks says nothing of the address either.
    assert_eq!(from("win@prize.notatld", Proof::Unread), None);
}

#[test]
fn letters_that_hide_what_a_name_says_are_quiet() {
    let odd = |name: &str, subject: &str| {
        let mail = Mail::from(name, "info@qzlorem.com").subject(subject);
        quiet(&mail.check(&Senders::default()), |s| {
            matches!(s, Sign::OddLetters { .. })
        })
    };
    assert!(odd("Netfl\u{456}x", ""));
    assert!(odd("", "Your pa\u{200b}ssword"));
    assert!(odd("", "Y\u{43e}ur acc\u{43e}unt"));
    // One slip of the keyboard in a subject, a family emoji, a soft hyphen, another script.
    assert!(!odd("", "Meeting t\u{43e}day"));
    assert!(!odd("", "Hi \u{1f468}\u{200d}\u{1f469}\u{200d}\u{1f467}"));
    assert!(!odd("", "News\u{ad}letter"));
    assert!(!odd("Анна", "Привет"));
}

#[test]
fn mail_that_poses_as_the_users_own_mailbox_is_quiet() {
    let mut senders = Senders::default();
    senders.set_own(&["Me@myco.com".into()]);
    let mail = |name: &str, subject: &str, html: &str| {
        Mail::from(name, "info@qzlorem.com")
            .subject(subject)
            .page(html)
            .proven(Proof::Elsewhere)
            .check(&senders)
    };
    let link = r#"<p>Qzlorem</p><a href="https://tk7731.net/c">Open</a>"#;
    for name in ["me@myco.com", "Myco Helpdesk", "myco.com support"] {
        assert!(
            quiet(&mail(name, "Password expired", link), |s| matches!(
                s,
                Sign::YourName { .. }
            )),
            "{name}"
        );
    }
    assert!(quiet(
        &mail("Qzlorem", "Your mailbox is almost full", link),
        |s| *s == Sign::MailboxNotice
    ));
    assert!(quiet(
        &mail(
            "Qzlorem",
            "Verify your details",
            "<p>Qzlorem</p><p>Dear me@myco.com,</p>"
        ),
        |s| *s == Sign::GreetsByAddress
    ));
    // The user's company in passing, and someone else's address.
    assert_eq!(mail("Qzlorem", "Lunch with Myco", link), None);
    assert_eq!(
        mail(
            "Qzlorem",
            "Verify",
            "<p>Qzlorem</p><p>Dear you@else.com,</p>"
        ),
        None
    );
}

#[test]
fn a_picture_alone_from_an_unproven_sender_is_quiet() {
    let html = r#"<img src="https://qzlorem.com/a.png">"#;
    let mail = |proof| {
        Mail::from("Qzlorem", "info@qzlorem.com")
            .page(html)
            .proven(proof)
            .check(&Senders::default())
    };
    assert!(quiet(&mail(Proof::Nothing), |s| *s == Sign::OnlyPicture));
    assert_eq!(mail(Proof::Sender), None);
    assert_eq!(mail(Proof::Unread), None);
}

#[test]
fn a_known_companys_name_is_quiet_once_the_mail_asks_or_isnt_proven() {
    let senders = knowing(&["store@shopify.com"]);
    let mail = |address: &str, subject: &str, proof| {
        Mail::from("Shopify", address)
            .subject(subject)
            .proven(proof)
            .check(&senders)
    };
    let claims: fn(&Sign) -> bool = |s| matches!(s, Sign::ClaimsCompany { .. });
    let from = "info@qzlorem.com";
    assert!(quiet(&mail(from, "News", Proof::Nothing), claims));
    assert!(quiet(
        &mail(from, "Your account is locked", Proof::Sender),
        claims
    ));
    assert_eq!(mail(from, "News", Proof::Sender), None);
    assert_eq!(mail("hi@shopifyemail.com", "News", Proof::Elsewhere), None);
}

#[test]
fn a_post_to_a_mailing_list_is_no_ones_second_mailbox() {
    let mut senders = knowing(&["jane@acme.com"]);
    senders.set_people([("Jane Park", "jane@acme.com")]);
    let mut post = Mail::from("Jane Park", "rk1988@gmail.com");
    assert!(quiet(&post.check(&senders), |s| matches!(
        s,
        Sign::KnownName { .. }
    )));
    post.on_list = true;
    assert_eq!(post.check(&senders), None);
}

#[test]
fn a_look_alike_link_in_an_older_quoted_message_is_not_the_senders() {
    let bad = ("www.bigbank.com", "https://www.bigbamk.com/");
    let mut reply = Mail::from("Qzlorem", "info@qzlorem.com").link(bad.0, bad.1);
    assert_eq!(level(reply.check(&Senders::default())), Some(Level::Strong));
    reply.blocks[0].quote = 1;
    assert_eq!(reply.check(&Senders::default()), None);
}

#[test]
fn a_company_is_known_as_soon_as_it_is_learnt_and_no_longer_once_reported() {
    let mut senders = Senders::default();
    let orgs = |senders: &Senders| {
        let mut orgs: Vec<_> = senders.companies().iter().map(|c| c.org.clone()).collect();
        orgs.sort();
        orgs
    };
    assert!(orgs(&senders).is_empty());
    for day in [0, 10, 20] {
        senders.heard("mail@acme.com", day * DAY);
    }
    assert_eq!(orgs(&senders), ["acme.com"]);
    senders.wrote("ana@globex.com");
    senders.set_own(&["me@initech.com".into()]);
    assert_eq!(orgs(&senders), ["acme.com", "globex.com", "initech.com"]);
    let was = senders.estrange("mail@acme.com");
    assert_eq!(orgs(&senders), ["globex.com", "initech.com"]);
    senders.restore(was);
    senders.report("mail@acme.com");
    assert_eq!(orgs(&senders), ["globex.com", "initech.com"]);
}

#[test]
fn kept_mail_is_learnt_from_once_until_it_is_cleared() {
    let mut senders = Senders::default();
    assert!(!senders.learnt_kept());
    let kept_mail = Kept {
        heard: [0, 10, 20]
            .map(|day| ("mail@acme.com".to_string(), day * DAY))
            .into(),
        wrote: vec!["ana@globex.com".to_string()],
    };
    senders.learn_kept(&kept_mail);
    assert!(senders.known("acme.com") && senders.known("globex.com"));
    let kept: Senders = serde_json::from_str(&serde_json::to_string(&senders).unwrap()).unwrap();
    assert!(kept.learnt_kept() && kept == senders);
    // Learnt already: the same again changes nothing.
    let mut again = kept.clone();
    again.learn_kept(&kept_mail);
    assert!(again == kept);
    assert!(!senders.forget().learnt_kept());
}
