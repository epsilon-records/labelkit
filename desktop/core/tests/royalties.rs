//! Royalties end to end on the fictional catalogue: a sales report in, statements out, an
//! a late report carried into the next period, and a payout run approved.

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
        gross: None,
        fee_percent: None,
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

/// Between the two period ends, so the payment lands in Q2 whatever day the test runs.
const APPROVED: &str = "2027-05-15T12:00:00Z";

#[test]
fn statements_carry_forward_and_pay_out() {
    let (cat, release) = catalogue();
    r::set_split(&cat, &release, "Rook Sable", "50%", None).unwrap();
    r::set_split(&cat, &release, "Lanthorn", "12,5", None).unwrap();
    assert!(
        r::set_split(&cat, &release, "Mira Okon", "40", None).is_err(),
        "shares can't pass 100%"
    );
    assert!(
        r::payees(&cat)
            .unwrap()
            .iter()
            .all(|p| p.payee.name != "Mira Okon"),
        "a rejected share leaves no payee behind"
    );
    let rook = r::payees(&cat)
        .unwrap()
        .into_iter()
        .find(|p| p.payee.name == "Rook Sable")
        .unwrap()
        .payee
        .id;
    assert!(
        r::add_entry(
            &cat,
            &rook,
            Some(&release),
            "advance",
            "2,00",
            "EUR",
            "2027-01-02",
            None
        )
        .is_err()
    );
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
    // 5.90 matched: Rook 2.95, Lanthorn 0.7375; the label keeps the rest. The unmatched 0.25
    // is not counted yet.
    assert_eq!(q1.label_micros["EUR"], 5_900_000 - 2_950_000 - 737_500);
    assert_eq!(q1.unmatched_micros["EUR"], 250_000);
    let st = r::statements(&cat, Some(&rook)).unwrap();
    assert_eq!(st.len(), 1);
    assert_eq!(
        (
            st[0].earned_micros,
            st[0].charged_micros,
            st[0].closing_micros
        ),
        (2_950_000, 0, 2_950_000)
    );
    assert!(
        r::close_period(&cat, "2027-01-01", "2027-03-31").is_err(),
        "a period closes once"
    );

    let pdf = r::statement_pdf(&cat, &st[0].id).unwrap();
    // An issued statement doesn't change when the split does, and its lines add up.
    let lines = r::statement_lines(&cat, &st[0].id).unwrap();
    assert_eq!(
        lines.iter().map(|l| l.amount_micros).sum::<i64>(),
        2_950_000
    );
    r::set_split(&cat, &release, "Rook Sable", "25", None).unwrap();
    assert_eq!(r::statement_lines(&cat, &st[0].id).unwrap(), lines);
    r::set_split(&cat, &release, "Rook Sable", "50", None).unwrap();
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

    // The unmatched Q1 row matches once the release has that recording, and is counted in Q2.
    cat.add_track(&release, "ZZX9T2699999", "Bonus Track", 1)
        .unwrap();
    assert_eq!(r::rematch(&cat).unwrap(), 1);

    // Payout: Rook has 2,95 due; the minimum stops Lanthorn's 0,73.
    let run = r::prepare_payout(&cat, "EUR", "0,80").unwrap();
    assert_eq!(run.items.len(), 1);
    assert_eq!(run.items[0].amount_micros, 2_950_000);
    assert!(
        r::approve_payout_at(&cat, &run.id, "Nate", "Q1 2027", APPROVED)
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
    assert!(
        r::approve_payout_at(&cat, &run.id, "Nate", "=HYPERLINK(1)", APPROVED).is_err(),
        "no spreadsheet formulas in the payment file"
    );
    let csv = r::approve_payout_at(&cat, &run.id, "Nate", "Q1 2027 royalties", APPROVED).unwrap();
    assert_eq!(
        csv,
        "name,iban,amount,currency,reference\nRook Sable,NL91ABNA0417164300,2.95,EUR,Q1 2027 royalties\n"
    );
    assert!(r::approve_payout_at(&cat, &run.id, "Nate", "x", APPROVED).is_err());
    assert_eq!(
        r::payment_file(&cat, &run.id).unwrap(),
        csv,
        "the file can be saved again"
    );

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
        // 50% of the late 1,00 and of the 0,25 that matched since.
        (2_950_000, 625_000, -2_950_000, 625_000)
    );
    assert_eq!(r::balances(&cat, &rook).unwrap()["EUR"], 625_000);

    // A run whose balances changed before approval is refused, not paid as drafted.
    let run = r::prepare_payout(&cat, "EUR", "0").unwrap();
    assert_eq!(
        run.items
            .iter()
            .find(|i| i.payee_id == rook)
            .unwrap()
            .amount_micros,
        620_000
    );
    assert!(
        r::prepare_payout(&cat, "EUR", "0").is_err(),
        "one open run per currency"
    );
    let correction =
        "Store;Country;UPC;ISRC;Quantity;Net Revenue\nStream C;FR;036000291452;;1;-0,600000\n";
    r::import_report(
        &cat,
        "Fictional Distributor",
        "correction.csv",
        correction,
        "2027-07-01",
        "2027-07-01",
        &mapping(),
    )
    .unwrap();
    r::close_period(&cat, "2027-07-01", "2027-09-30").unwrap();
    assert!(
        r::approve_payout_at(&cat, &run.id, "Nate", "Q2", "2027-10-02T10:00:00Z")
            .unwrap_err()
            .to_string()
            .contains("changed")
    );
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

fn sales_map(rate: Option<&str>) -> ReportMapping {
    ReportMapping {
        upc: Some("UPC".into()),
        store: Some("Shop".into()),
        net: "Net".into(),
        currency_column: Some("Currency".into()),
        decimal: '.',
        fee_percent: rate.map(str::to_owned),
        ..Default::default()
    }
}

fn sales(cat: &Catalogue, source: &str, data: &str, map: &ReportMapping) -> bool {
    r::import_report(
        cat,
        source,
        "sales.csv",
        data,
        "2027-01-01",
        "2027-03-31",
        map,
    )
    .is_ok()
}

#[test]
fn source_rates_are_frozen_at_import_and_isolated_between_catalogues() {
    let (cat, release) = catalogue();
    let (other, _) = catalogue();
    r::set_split(&cat, &release, "Artist", "50", None).unwrap();
    let csv = "UPC,Shop,Net,Currency\n036000291452,A,8,EUR\n036000291452,A,-0.000002,USD";
    assert!(sales(&cat, "Channel", csv, &sales_map(Some("20"))));
    assert_eq!(
        r::mapping(&cat, " Channel ").unwrap(),
        Some(sales_map(Some("20")))
    );
    assert!(r::mapping(&cat, "Elsewhere").unwrap().is_none());
    assert!(r::mapping(&other, "Channel").unwrap().is_none());
    assert!(sales(
        &cat,
        "Channel",
        "UPC,Shop,Net,Currency\n036000291452,B,-1.5,EUR",
        &sales_map(Some("25,0%"))
    ));
    let period = r::close_period(&cat, "2027-01-01", "2027-03-31").unwrap();
    let statements = r::statements(&cat, None).unwrap();
    assert_eq!(statements.len(), 2);
    for st in statements {
        let lines = r::statement_breakdown(&cat, &st.id).unwrap();
        assert_eq!(lines.len(), 1);
        let line = &lines[0];
        assert_eq!(line.basis, "Derived");
        assert_eq!(line.percent, "50");
        let (gross, fee, net, artist) = if st.currency == "EUR" {
            (8_000_000, 1_500_000, 6_500_000, 3_250_000)
        } else {
            // -2 micros at 20% gives -2.5 micros, rounded away from zero.
            assert_eq!(st.currency, "USD");
            (-3, -1, -2, -1)
        };
        assert_eq!(
            r::parse_amount(line.gross.as_ref().unwrap(), ','),
            Some(gross)
        );
        assert_eq!(r::parse_amount(line.fee.as_ref().unwrap(), ','), Some(fee));
        assert_eq!(r::parse_amount(&line.net, ','), Some(net));
        assert_eq!(r::parse_amount(&line.artist, ','), Some(artist));
        assert_eq!(st.earned_micros, artist);
        assert_eq!(period.label_micros[&st.currency] + artist, net);
        assert!(r::statement_breakdown(&other, &st.id).unwrap().is_empty());
        assert!(r::statement_pdf(&other, &st.id).is_err());
        assert!(r::statement_pdf(&cat, &st.id).unwrap().starts_with(b"%PDF"));
    }
}

#[test]
fn reported_mixed_and_missing_gross_preserve_net_and_history() {
    let (cat, release) = catalogue();
    r::set_split(&cat, &release, "Artist", "75", None).unwrap();
    let mut map = sales_map(None);
    map.gross = Some("Gross".into());
    assert!(sales(
        &cat,
        "First",
        "UPC,Shop,Net,Currency,Gross\n036000291452,A,-8,EUR,-10\n036000291452,A,2,USD,3\n036000291452,A,4,GBP,\n036000291452,B,2,GBP,3",
        &map
    ));
    assert!(sales(
        &cat,
        "Second",
        "UPC,Shop,Net,Currency\n036000291452,A,1,USD",
        &sales_map(Some("0"))
    ));
    r::close_period(&cat, "2027-01-01", "2027-03-31").unwrap();
    let statements = r::statements(&cat, None).unwrap();
    assert_eq!(statements.len(), 3);
    cat.update_release(&release, "title", Some("Later title"))
        .unwrap();
    r::set_split(&cat, &release, "Artist", "30", None).unwrap();
    assert!(sales(
        &cat,
        "First",
        "UPC,Shop,Net,Currency\n036000291452,A,3,GBP",
        &sales_map(Some("50"))
    ));
    for st in statements {
        let rows = r::statement_breakdown(&cat, &st.id).unwrap();
        let row = &rows[0];
        assert_ne!(row.release, "Later title");
        assert_eq!(row.percent, "75");
        let expected = match st.currency.as_str() {
            "EUR" => (
                "Reported",
                Some("-10,00 EUR"),
                Some("-2,00 EUR"),
                "-8,00 EUR",
                "-6,00 EUR",
            ),
            "USD" => (
                "Reported + derived",
                Some("4,00 USD"),
                Some("1,00 USD"),
                "3,00 USD",
                "2,25 USD",
            ),
            "GBP" => ("Unknown", None, None, "6,00 GBP", "4,50 GBP"),
            _ => panic!(),
        };
        assert_eq!(
            (
                row.basis.as_str(),
                row.gross.as_deref(),
                row.fee.as_deref(),
                row.net.as_str(),
                row.artist.as_str()
            ),
            expected
        );
    }
}

#[test]
fn reject_invalid_rates_and_mappings_without_remembering_them() {
    let (cat, _) = catalogue();
    let csv = "UPC,Shop,Net,Currency,Gross\n036000291452,A,20,EUR,invalid";
    for rate in [
        "-1",
        "100",
        "101",
        "1e1",
        "NaN",
        "1.00001",
        "1%%",
        "USD 5",
        "0.0000001",
    ] {
        assert!(
            !sales(&cat, "Channel", csv, &sales_map(Some(rate))),
            "{rate}"
        );
    }
    let mut map = sales_map(Some("5"));
    map.gross = Some("Gross".into());
    assert!(!sales(&cat, "Channel", &csv.replace("invalid", "25"), &map));
    map.fee_percent = None;
    assert!(!sales(&cat, "Channel", csv, &map));
    map.gross = Some("Net".into());
    assert!(!sales(&cat, "Channel", csv, &map));
    assert!(!sales(
        &cat,
        "Channel",
        &csv.replace(",20,", ",999999999,"),
        &sales_map(Some("99.9999"))
    ));
    assert!(r::reports(&cat).unwrap().is_empty());
    assert!(r::mapping(&cat, "Channel").unwrap().is_none());
    let old: ReportMapping = serde_json::from_str(r#"{"net":"Net","decimal":"."}"#).unwrap();
    assert!(old.gross.is_none() && old.fee_percent.is_none());
}

#[test]
fn item_158_signed_scope_and_currency_example() {
    let half = |net| r::share(net, 500_000);
    let earned = half(100_010_000) + half(20_010_000);
    assert_eq!(earned, 60_010_000);
    let a = earned - 80_000_000;
    assert_eq!(a, -19_990_000);
    let amended = a + half(-2_000_000);
    assert_eq!(amended, -20_990_000);
    for (net, currency, display, residual) in [
        (40_010_000, "EUR", "20,00 EUR", 5000),
        (30_030_000, "USD", "15,02 USD", -5000),
    ] {
        let exact = half(net);
        assert_eq!(r::format_money(exact, currency), display);
        assert_eq!(r::format_money(-exact, currency), format!("-{display}"));
        assert_eq!(
            exact
                - if currency == "EUR" {
                    20_000_000
                } else {
                    15_020_000
                },
            residual
        );
    }
}
