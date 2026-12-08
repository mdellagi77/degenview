//! Reading and writing the OCC spelling of a contract: the symbol a statement's row carries and
//! the one the page and the charts file a leg under.

use super::{Contract, OptionRight, occ_symbol, parse_occ};
use degenview_market_core::calendar::days_from_civil;

fn contract(
    underlying: &str,
    year: i64,
    month: i64,
    day: i64,
    right: OptionRight,
    strike: f64,
) -> Contract {
    Contract {
        underlying: underlying.to_owned(),
        expiry_day: days_from_civil(year, month, day),
        right,
        strike,
    }
}

#[test]
fn a_symbol_reads_back_as_the_contract_it_was_written_for() {
    for contract in [
        contract("GRAB", 2027, 12, 17, OptionRight::Call, 4.5),
        contract("BRK B", 2027, 1, 15, OptionRight::Put, 450.0),
        contract("AAPL1", 2026, 11, 20, OptionRight::Call, 0.5),
        // A ticker longer than the six characters the padded spelling leaves it.
        contract("GOOGLL", 2029, 6, 30, OptionRight::Put, 1_234.5),
    ] {
        let symbol = occ_symbol(&contract).expect("a symbol");
        assert_eq!(parse_occ(&symbol), Some(contract.clone()), "{symbol}");
    }
}

#[test]
fn a_share_class_keeps_its_space_under_the_padded_spelling() {
    let contract = contract("BRK B", 2027, 1, 15, OptionRight::Call, 450.0);
    assert_eq!(
        occ_symbol(&contract).as_deref(),
        Some("BRK B 270115C00450000")
    );
}

/// A contract the eight-digit strike or the two-digit year cannot carry has no symbol to store.
#[test]
fn a_contract_the_spelling_cannot_hold_has_no_symbol() {
    let mut far = contract("GRAB", 2100, 1, 15, OptionRight::Call, 4.5);
    assert_eq!(occ_symbol(&far), None);
    far = contract("GRAB", 1999, 1, 15, OptionRight::Call, 4.5);
    assert_eq!(occ_symbol(&far), None);
    far = contract("GRAB", 2027, 1, 15, OptionRight::Call, 0.0);
    assert_eq!(occ_symbol(&far), None);
    far = contract("GRAB", 2027, 1, 15, OptionRight::Call, 100_000.0);
    assert_eq!(occ_symbol(&far), None);
    far = contract("  ", 2027, 1, 15, OptionRight::Call, 4.5);
    assert_eq!(occ_symbol(&far), None);
}
