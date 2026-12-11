//! Royalties end to end on the fictional catalogue: a sales report in, statements out, an
//! advance recouped, a late report carried into the next period, and a payout run approved.

use labelkit_core::royalties::{self as r, ReportMapping};
use labelkit_core::{Catalogue, ern_import};

const ALBUM: &str = include_str!("fixtures/two-disc-album.xml");

fn catalogue() -> (Catalogue, String) {
    let cat = Catalogue::open_in_memory("tester").unwrap();
    let plan = ern_import::parse(&[("album.xml".into(), ALBUM.into())]);
    ern_import::apply(&cat, &plan).unwrap();
    let id = cat.release_by_upc("036000291452").unwrap().unwrap().id;
    (cat, id)
}

fn mapping() -> ReportMapping {
    ReportMapping {
        isrc: Some("ISRC".into()),
        upc: Some("UPC".into()),
        store: Some("Store".into()),
        territory: Some("Country".into()),
        units: Some("Quantity".into()),
        net: "Net Revenue".into(),
        currency_column: None,
        currency: Some("eur".into()),
        decimal: ',',
    }
}

const Q1: &str = "\u{feff}Store;Country;UPC;ISRC;Quantity;Net Revenue\n\
Stream A;NL;0036000291452;ZZX9T2600001;1000;3,000000\n\
Stream A;DE;;ZZX9T2600002;500;1,500000\n\
Download B;NL;036000291452;;2;1,4\n\
Stream A;NL;;ZZX9T2699999;10;0,25\n";

#[test]
fn statements_recoup_carry_forward_and_pay_out() {
    let (cat, release) = catalogue();
    r::set_split(&cat, &release, "Rook Sable", "50%", None).unwrap();
    r::set_split(&cat, &release, "Lanthorn", "12,5", None).unwrap();
    assert!(
        r::set_split(&cat, &release, "Mira Okon", "40", None).is_err(),
        "shares can't pass 100%"
    );
    let rook = r::payees(&cat)
        .unwrap()
        .into_iter()
        .find(|p| p.payee.name == "Rook Sable")
        .unwrap()
        .payee
        .id;
    r::add_entry(
        &cat,
        &rook,
        Some(&release),
        "advance",
        "2,00",
        "EUR",
        "2027-01-02",
        Some("signing advance"),
    )
    .unwrap();

    let preview = r::preview(&cat, "Fictional Distributor", Q1).unwrap();
    assert_eq!(preview.delimiter, ';');
    assert_eq!(preview.headers[5], "Net Revenue");

    let imp = r::import_report(
        &cat,
        "Fictional Distributor",
        "q1.csv",
        Q1,
        "2027-01-01",
        "2027-03-31",
        &mapping(),
    )
    .unwrap();
    assert_eq!((imp.rows, imp.matched, imp.unmatched), (4, 3, 1));
    assert_eq!(imp.totals["EUR"], 6_150_000);
    assert!(
        r::import_report(
            &cat,
            "Fictional Distributor",
            "again.csv",
            Q1,
            "2027-01-01",
            "2027-03-31",
            &mapping()
        )
        .is_err()
    );
    // The mapping is remembered for the next report from this source.
    assert_eq!(
        r::preview(&cat, "Fictional Distributor", Q1).unwrap().saved,
        Some(mapping())
    );

    let q1 = r::close_period(&cat, "2027-01-01", "2027-03-31").unwrap();
    assert_eq!((q1.reports, q1.statements), (1, 2));
    // 5.90 matched: Rook 2.95, Lanthorn 0.7375; the label keeps the rest and the unmatched 0.25.
    assert_eq!(q1.label_micros["EUR"], 6_150_000 - 2_950_000 - 737_500);
    let st = r::statements(&cat, Some(&rook)).unwrap();
    assert_eq!(st.len(), 1);
    assert_eq!(
        (
            st[0].earned_micros,
            st[0].charged_micros,
            st[0].closing_micros
        ),
        (2_950_000, -2_000_000, 950_000)
    );
    assert!(
        r::close_period(&cat, "2027-01-01", "2027-03-31").is_err(),
        "a period closes once"
    );

    let pdf = r::statement_pdf(&cat, &st[0].id).unwrap();
    assert!(pdf.starts_with(b"%PDF"));
    if let Ok(dir) = std::env::var("ERN_FIXTURE_DIR") {
        std::fs::write(std::path::Path::new(&dir).join("statement.pdf"), &pdf).unwrap();
    }

    // A report for Q1 that arrives after Q1 closed goes into Q2.
    let late =
        "Store;Country;UPC;ISRC;Quantity;Net Revenue\nStream C;FR;036000291452;;100;1,000000\n";
    r::import_report(
        &cat,
        "Fictional Distributor",
        "q1-late.csv",
        late,
        "2027-01-01",
        "2027-03-31",
        &mapping(),
    )
    .unwrap();
    assert!(
        r::remove_report(
            &cat,
            &r::reports(&cat)
                .unwrap()
                .iter()
                .find(|x| x.closed)
                .unwrap()
                .id
        )
        .is_err()
    );

    // Payout: Rook has 0,95 due; the minimum stops Lanthorn's 0,73.
    let run = r::prepare_payout(&cat, "EUR", "0,80").unwrap();
    assert_eq!(run.items.len(), 1);
    assert_eq!(run.items[0].amount_micros, 950_000);
    assert!(
        r::approve_payout(&cat, &run.id, "Nate", "Q1 2027")
            .unwrap_err()
            .to_string()
            .contains("IBAN")
    );
    r::update_payee(
        &cat,
        &rook,
        Some("rook@example.com"),
        Some("NL91 ABNA 0417 1643 00"),
    )
    .unwrap();
    let csv = r::approve_payout(&cat, &run.id, "Nate", "Q1 2027 royalties").unwrap();
    assert_eq!(
        csv,
        "name,iban,amount,currency,reference\nRook Sable,NL91ABNA0417164300,0.95,EUR,Q1 2027 royalties\n"
    );
    assert!(r::approve_payout(&cat, &run.id, "Nate", "x").is_err());

    let q2 = r::close_period(&cat, "2027-04-01", "2027-06-30").unwrap();
    assert_eq!(q2.reports, 1);
    let st = r::statements(&cat, Some(&rook)).unwrap();
    let latest = &st[0];
    assert_eq!(latest.period_end, "2027-06-30");
    assert_eq!(
        (
            latest.opening_micros,
            latest.earned_micros,
            latest.paid_micros,
            latest.closing_micros
        ),
        (950_000, 500_000, -950_000, 500_000)
    );
    assert_eq!(r::balances(&cat, &rook).unwrap()["EUR"], 500_000);
}

#[test]
fn bad_reports_are_refused_with_reasons() {
    let (cat, _) = catalogue();
    let mut m = mapping();
    m.net = "Nope".into();
    assert!(
        r::import_report(&cat, "X", "a.csv", Q1, "2027-01-01", "2027-03-31", &m)
            .unwrap_err()
            .to_string()
            .contains("no column")
    );
    assert!(
        r::import_report(
            &cat,
            "X",
            "a.csv",
            Q1,
            "2027-03-31",
            "2027-01-01",
            &mapping()
        )
        .is_err()
    );
    let mut m = mapping();
    m.currency = None;
    assert!(r::import_report(&cat, "X", "a.csv", Q1, "2027-01-01", "2027-03-31", &m).is_err());
    let junk = "Store;UPC;ISRC;Net Revenue\nA;;;not a number\n";
    let mut m = mapping();
    m.territory = None;
    m.units = None;
    assert!(r::import_report(&cat, "X", "b.csv", junk, "2027-01-01", "2027-03-31", &m).is_err());
}
