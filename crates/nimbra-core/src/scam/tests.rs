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
fn a_known_companys_name_inside_a_new_domain_is_quiet() {
    let senders = knowing(&["store@shopify.com"]);
    let fake = Mail::from("Shopify", "no-reply@verify-shopify.com")
        .link("Verify payouts", "https://verify-shopify.com/login");
    let verdict = fake.check(&senders);
    assert_eq!(level(verdict.clone()), Some(Level::Quiet));
    assert!(has(
        &verdict,
        |s| matches!(s, Sign::NameInDomain { like, .. } if like == "shopify.com")
    ));
    assert!(has(&verdict, |s| matches!(s, Sign::FirstFromDomain { .. })));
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
fn the_same_name_under_another_ending_is_quiet() {
    let senders = knowing(&["hi@shopify.com"]);
    let verdict = Mail::from("Shopify", "hi@shopify.co").check(&senders);
    assert_eq!(level(verdict), Some(Level::Quiet));
    // A domain sign alone, with nothing passing for the company, shows nothing.
    assert_eq!(Mail::from("Shop", "hi@shopify.co").check(&senders), None);
}

#[test]
fn a_second_domain_signed_by_the_known_company_is_not_warned_about() {
    let senders = knowing(&["billing@acme.com"]);
    let mut real = Mail::from("Acme Billing", "billing@acme-invoices.com");
    real.signers = vec!["acme.com".into()];
    assert_eq!(real.check(&senders), None);
}

#[test]
fn a_shared_mail_service_signature_is_no_proof() {
    let senders = knowing(&["billing@acme.com"]);
    let mut fake = Mail::from("Acme Billing", "billing@acme-invoices.com");
    fake.signers = vec!["sendgrid.net".into()];
    assert_eq!(level(fake.check(&senders)), Some(Level::Quiet));
}

#[test]
fn a_few_quick_messages_dont_make_a_domain_familiar() {
    let mut senders = knowing(&["store@shopify.com"]);
    for day in [30, 31, 32, 33] {
        senders.heard("x@verify-shopify.com", day * DAY);
    }
    let verdict = Mail::from("Shopify", "x@verify-shopify.com").check(&senders);
    assert_eq!(level(verdict), Some(Level::Quiet));
    for day in [40, 47] {
        senders.heard("x@verify-shopify.com", day * DAY);
    }
    // Familiar itself now, but still a look-alike of a known domain.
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
    let mail = Mail::from("Shopify", "news@shopifyemail.com");
    assert!(mail.check(&senders).is_some());
    senders.trust("news@shopifyemail.com");
    assert_eq!(mail.check(&senders), None);
}

#[test]
fn link_text_showing_another_site_is_strong_when_the_sender_passes_for_it() {
    let mail = Mail::from("PayPal", "alerts@mybank.com").link(
        "www.paypal.com/account",
        "https://secure-login-pp.top/account",
    );
    let verdict = mail.check(&Senders::default());
    assert_eq!(level(verdict.clone()), Some(Level::Strong));
    assert!(has(
        &verdict,
        |s| matches!(s, Sign::LinkMismatch { shown, opens, strong: true }
        if shown == "paypal.com" && opens == "secure-login-pp.top")
    ));
    // A link through another site alone is how real mail tracks clicks: a reason at most.
    let bank = Mail::from("Bank", "alerts@mybank.com").link(
        "www.paypal.com/account",
        "https://secure-login-pp.top/account",
    );
    assert_eq!(bank.check(&Senders::default()), None);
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
    assert!(has(&verdict, |s| matches!(s, Sign::LinkLookAlike { opens, .. } if opens == "wwwbigbank.com")));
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
fn naming_the_shown_site_in_the_address_is_no_excuse() {
    for href in [
        "https://evil.net/www.paypal.com/login",
        "https://evil.net/c?u=https%3A%2F%2Fwww.paypal.com%2F",
    ] {
        let mail = Mail::from("PayPal", "news@shop.com").link("www.paypal.com", href);
        assert!(
            has(&mail.check(&Senders::default()), |s| matches!(
                s,
                Sign::LinkMismatch { .. }
            )),
            "{href}"
        );
        assert!(link_warning("www.paypal.com", href, &["shop.com".into()]).is_some());
    }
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
fn a_link_to_a_number_address_is_strong() {
    let mail = Mail::from("IT", "it@example.com").link("Reset", "http://192.0.2.7/reset");
    assert_eq!(level(mail.check(&Senders::default())), Some(Level::Strong));
}

#[test]
fn a_known_company_from_a_personal_mailbox_is_strong() {
    let senders = knowing(&["service@paypal.com"]);
    let verdict = Mail::from("PayPal Support", "paypal.help2026@gmail.com").check(&senders);
    assert_eq!(level(verdict.clone()), Some(Level::Strong));
    assert!(has(&verdict, |s| matches!(s, Sign::PersonalMailbox { .. })));
    // A friend at Gmail is nobody's company.
    assert_eq!(
        Mail::from("Ana Lima", "ana@gmail.com").check(&senders),
        None
    );
}

#[test]
fn another_address_in_the_senders_name_is_strong() {
    let mail = Mail::from("support@apple.com", "x@mailer.net");
    assert!(has(&mail.check(&Senders::default()), |s| matches!(
        s,
        Sign::AddressInName { .. }
    )));
    let own = Mail::from("ana@example.com", "ana@example.com");
    assert_eq!(own.check(&Senders::default()), None);
}

#[test]
fn files_made_to_pass_for_another_kind_are_strong() {
    let senders = knowing(&["hr@acme.com"]);
    for name in ["invoice.pdf.exe", "photo\u{202e}gpj.exe"] {
        let mail = Mail::from("HR", "hr@acme.com").file(name);
        assert_eq!(level(mail.check(&senders)), Some(Level::Strong), "{name}");
    }
    let page = Mail::from("Billing", "billing@new-vendor.com").file("invoice.html");
    assert_eq!(level(page.check(&senders)), Some(Level::Strong));
    let known_page = Mail::from("HR", "hr@acme.com").file("report.html");
    assert_eq!(known_page.check(&senders), None);
}

#[test]
fn failed_checks_warn_only_under_an_enforced_policy() {
    let mut forged = Mail::from("Bank", "alerts@mybank.com");
    forged.authenticity = Authenticity::Fail;
    // p=none: lists and forwarding fail it every day; a reason, never a warning alone.
    assert_eq!(forged.check(&Senders::default()), None);
    forged.enforced = true;
    assert_eq!(
        level(forged.check(&Senders::default())),
        Some(Level::Strong)
    );
    // An unsubscribe link, which anyone can add, doesn't excuse it.
    forged.unsubscribe = Some("https://mybank.com/u".into());
    assert_eq!(
        level(forged.check(&Senders::default())),
        Some(Level::Strong)
    );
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
        assert_eq!(level(verdict), Some(Level::Strong), "{name}");
    }
}

#[test]
fn someone_you_write_to_from_a_strange_address_is_strong() {
    let mut senders = knowing(&["store@shopify.com"]);
    senders.set_people([
        ("Jane Park", "jane@acme.com"),
        ("Ana Lima", "ana.lima@gmail.com"),
    ]);
    let verdict = Mail::from("Jane Park", "jane.park.ceo@gmail.com").check(&senders);
    assert!(has(
        &verdict,
        |s| matches!(s, Sign::KnownName { usual, .. } if usual == "jane@acme.com")
    ));
    assert_eq!(level(verdict), Some(Level::Strong));
    // Her own address, a colleague's address at her company, and friends you write to.
    assert_eq!(
        Mail::from("Jane Park", "jane@acme.com").check(&senders),
        None
    );
    assert_eq!(
        Mail::from("Ana Lima", "ana.lima@gmail.com")
            .file("menu.html")
            .check(&senders),
        None
    );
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
    let mail = mail.link("www.acme.com", "https://acrne.com/x");
    let verdict = mail.check(&knowing(&["jane@acme.com"]));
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
fn a_company_page_on_a_free_hosting_service_is_strong() {
    let mail = Mail::from("Charles Schwab", "postmaster@roadsoft.nl")
        .link("Download statement", "https://stat-94261.web.app/statement")
        .link("Unsubscribe", "https://click.mail.schwab.com/?qs=1");
    let verdict = mail.check(&Senders::default());
    assert_eq!(level(verdict.clone()), Some(Level::Strong));
    assert!(has(
        &verdict,
        |s| matches!(s, Sign::HostedPage { site, .. } if site == "schwab.com")
    ));
}

#[test]
fn signers_are_read_from_the_providers_own_results() {
    let results = "mx.google.com; dkim=pass header.i=@acme.com header.s=k1 header.d=mail.acme.com; dkim=fail header.d=evil.example; dmarc=pass header.from=acme-invoices.com";
    assert_eq!(
        crate::mail::signers(results, &crate::mail::Receiver::Gmail),
        vec!["acme.com".to_string()]
    );
}

/// Counts what the checks find in a folder of .eml files (`SCAM_CORPUS`), with no sender
/// history: `cargo test -p nimbra-core --lib corpus -- --ignored --nocapture`.
#[test]
#[ignore]
fn corpus() {
    let Ok(dir) = std::env::var("SCAM_CORPUS") else {
        return;
    };
    let receiver = crate::mail::Receiver::Imap(
        std::env::var("SCAM_RECEIVER").unwrap_or_else(|_| "outlook.com".into()),
    );
    let keys = crate::smime::Keys::default();
    let mut senders = Senders::default();
    for org in std::env::var("SCAM_KNOWN").unwrap_or_default().split(',') {
        senders.wrote(&format!("x@{}", org.trim()));
    }
    let mut misses = Vec::new();
    let (mut total, mut strong, mut quiet) = (0, 0, 0);
    let mut kinds: HashMap<String, usize> = HashMap::new();
    for entry in std::fs::read_dir(dir).unwrap().flatten() {
        let Ok(raw) = std::fs::read(entry.path()) else {
            continue;
        };
        let Some(message) = crate::mime::message(&raw, "k", &receiver, &keys) else {
            continue;
        };
        total += 1;
        match check(&Input::of_message(&message), &senders) {
            Some(v) => {
                match v.level {
                    Level::Strong => strong += 1,
                    Level::Quiet => quiet += 1,
                }
                for sign in &v.signs {
                    let name = serde_json::to_value(sign).unwrap()["sign"]
                        .as_str()
                        .unwrap()
                        .to_string();
                    *kinds.entry(name).or_default() += 1;
                }
            }
            None if misses.len() < 40 && (total % 7 == 0 || std::env::var("SCAM_ALL").is_ok()) => {
                misses.push(format!(
                    "{} <{}> | {}",
                    message.from.name,
                    message.from.address,
                    links(&Input::of_message(&message))
                        .iter()
                        .take(2)
                        .map(|l| format!(
                            "[{}]->{}",
                            l.text.chars().take(30).collect::<String>(),
                            l.href.chars().take(50).collect::<String>()
                        ))
                        .collect::<Vec<_>>()
                        .join(" ")
                ))
            }
            None => {}
        }
    }
    let mut kinds: Vec<_> = kinds.into_iter().collect();
    kinds.sort_by(|a, b| b.1.cmp(&a.1));
    for miss in &misses {
        println!("MISS {miss}");
    }
    println!("total {total} strong {strong} quiet {quiet} kinds {kinds:?}");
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
fn a_company_mailbox_at_a_personal_provider_you_answered_is_not_warned_about() {
    // A partner who writes from a webmail account named for your own company.
    let mut senders = knowing(&["orders@myco.com"]);
    senders.set_own(&["me@myco.com".to_string()]);
    let mut mail = Mail::from("myco", "myco@webmail.cn.example");
    let unanswered = mail.check(&senders);
    mail.answered = true;
    assert_eq!(mail.check(&senders), None);
    // Unanswered it is still told, but never as the first mail from a mail provider.
    assert!(!has(&unanswered, |s| matches!(s, Sign::FirstFromDomain { .. })));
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

#[test]
fn a_service_writing_for_a_company_you_know_is_not_warned_about() {
    let senders = knowing(&["hello@harborgrill.com", "info@campco.com"]);
    // Replies go back to the company.
    let mut trip = Mail::from("Camp Co", "notifications@eventplatform.com");
    trip.reply_to = Some(Person {
        name: String::new(),
        address: "info@campco.com".into(),
    });
    assert_eq!(trip.check(&senders), None);
    // A receipt that links to the restaurant's own site.
    let receipt = Mail::from("Harbor Grill Restaurant", "no-reply@receiptsvc.com")
        .link("Visit us", "https://www.harborgrill.com/")
        .link("View receipt", "https://receiptsvc.com/r/1");
    assert_eq!(receipt.check(&senders), None);
    // Leading nowhere near the company, the claim is still told.
    let fake = Mail::from("Harbor Grill", "no-reply@receiptsvc.com")
        .link("View receipt", "https://receiptsvc.com/r/1");
    assert!(has(&fake.check(&senders), |s| matches!(s, Sign::ClaimsCompany { .. })));
}
