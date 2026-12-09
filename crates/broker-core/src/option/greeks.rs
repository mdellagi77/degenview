//! An option's price sensitivities: delta, gamma, theta and vega.
//!
//! The figures are the model's, not the market's. The volatility is the contract's implied
//! volatility as a venue publishes it; the price is Black-Scholes-Merton's, and the American
//! early-exercise premium is Barone-Adesi and Whaley's approximation. Nothing here reads the
//! network or writes a word for a person: the page names the units and says where the volatility
//! came from.
//!
//! Delta and gamma are per share of the underlying, theta is per calendar day and vega is per one
//! percentage point of volatility, which is how a broker's option chain writes them. One contract
//! stands for a hundred shares, so a contract's figures are these times a hundred; a position's are
//! a contract's times its contracts and side.

use super::OptionRight;

/// One contract's price sensitivities.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Greeks {
    /// The change in the option's price for a one-unit change in the underlying.
    pub delta: f64,
    /// The change in delta for a one-unit change in the underlying.
    pub gamma: f64,
    /// The change in the option's price for one calendar day passing.
    pub theta: f64,
    /// The change in the option's price for a one percentage point change in volatility.
    pub vega: f64,
}

/// The days in a year the model counts: theta is a calendar-day change.
const DAYS: f64 = 365.0;
/// The finite difference that reads the American price's derivatives.
const STEP: f64 = 1.0e-4;
/// One point of volatility is a hundredth of its fraction.
const VOL_STEP: f64 = 0.01;

/// The greeks of a European option, from Black-Scholes-Merton.
///
/// `spot` is the underlying's price, `strike` the contract's, `years` the time left to expiry,
/// `rate` the risk-free rate and `dividend_yield` the underlying's continuous dividend yield, both
/// as fractions (`0.04` is 4%). `volatility` is the contract's implied volatility as a fraction.
///
/// `None` for anything the model cannot price: a number it cannot hold, or no underlying, strike,
/// time or volatility to price it with.
pub fn european(
    right: OptionRight,
    spot: f64,
    strike: f64,
    years: f64,
    rate: f64,
    dividend_yield: f64,
    volatility: f64,
) -> Option<Greeks> {
    inputs(spot, strike, years, rate, dividend_yield, volatility)?;
    let sqrt_t = years.sqrt();
    let (d1, d2) = d1_d2(spot, strike, years, rate - dividend_yield, volatility);
    let discount_q = (-dividend_yield * years).exp();
    let discount_r = (-rate * years).exp();
    let density = normal_pdf(d1);
    let delta = match right {
        OptionRight::Call => discount_q * normal_cdf(d1),
        OptionRight::Put => discount_q * (normal_cdf(d1) - 1.0),
    };
    let gamma = discount_q * density / (spot * volatility * sqrt_t);
    let vega = spot * discount_q * density * sqrt_t / 100.0;
    let theta_year = match right {
        OptionRight::Call => {
            -spot * discount_q * density * volatility / (2.0 * sqrt_t)
                - rate * strike * discount_r * normal_cdf(d2)
                + dividend_yield * spot * discount_q * normal_cdf(d1)
        }
        OptionRight::Put => {
            -spot * discount_q * density * volatility / (2.0 * sqrt_t)
                + rate * strike * discount_r * normal_cdf(-d2)
                - dividend_yield * spot * discount_q * normal_cdf(-d1)
        }
    };
    greeks(delta, gamma, theta_year / DAYS, vega)
}

/// The greeks of an American option: Black-Scholes-Merton with Barone-Adesi and Whaley's
/// early-exercise premium, which a call on an underlying that pays no dividend never takes (it is
/// the European contract then).
///
/// [`european`] documents the inputs and the units. A model that cannot carry the American
/// early-exercise premium, or a rate at which the premium's boundary has no solution, falls back to
/// the European greeks rather than inventing a figure.
pub fn american(
    right: OptionRight,
    spot: f64,
    strike: f64,
    years: f64,
    rate: f64,
    dividend_yield: f64,
    volatility: f64,
) -> Option<Greeks> {
    inputs(spot, strike, years, rate, dividend_yield, volatility)?;
    // A call on a share that pays nothing is never exercised early, so it is the European
    // contract exactly.
    if right == OptionRight::Call && dividend_yield <= 0.0 {
        return european(right, spot, strike, years, rate, dividend_yield, volatility);
    }
    // Barone-Adesi and Whaley's boundary divides by (1 - e^(-rT)), which is zero without a rate.
    // With no rate there is no carry to make early exercise pay.
    if rate <= 0.0 {
        return european(right, spot, strike, years, rate, dividend_yield, volatility);
    }
    let price = |spot: f64, years: f64, volatility: f64| {
        american_price(right, spot, strike, years, rate, dividend_yield, volatility)
    };
    let now = price(spot, years, volatility)?;
    let step = (spot * STEP).max(1.0e-4);
    let up = price(spot + step, years, volatility)?;
    let down = price(spot - step, years, volatility)?;
    let delta = (up - down) / (2.0 * step);
    let gamma = (up - 2.0 * now + down) / (step * step);
    // The day that passes: a contract with one day left ends on its intrinsic value.
    let theta = if years > 1.0 / DAYS {
        price(spot, years - 1.0 / DAYS, volatility)? - now
    } else {
        intrinsic(right, spot, strike) - now
    };
    let vega = if volatility > VOL_STEP {
        (price(spot, years, volatility + VOL_STEP)? - price(spot, years, volatility - VOL_STEP)?)
            / 2.0
    } else {
        price(spot, years, volatility + VOL_STEP)? - now
    };
    greeks(delta, gamma, theta, vega)
}

/// The American price of one contract: Barone-Adesi and Whaley's early-exercise premium over the
/// European one, or the intrinsic value once the contract has run out.
fn american_price(
    right: OptionRight,
    spot: f64,
    strike: f64,
    years: f64,
    rate: f64,
    dividend_yield: f64,
    volatility: f64,
) -> Option<f64> {
    if years <= 0.0 {
        return (spot.is_finite() && strike.is_finite()).then(|| intrinsic(right, spot, strike));
    }
    inputs(spot, strike, years, rate, dividend_yield, volatility)?;
    let european = european_price(right, spot, strike, years, rate, dividend_yield, volatility)?;
    if right == OptionRight::Call && dividend_yield <= 0.0 {
        return Some(european);
    }
    if rate <= 0.0 {
        return Some(european);
    }
    let carry = rate - dividend_yield;
    let m = 2.0 * rate / (volatility * volatility);
    let n = 2.0 * carry / (volatility * volatility);
    let boundary = 1.0 - (-rate * years).exp();
    if boundary <= 0.0 {
        return Some(european);
    }
    let root = (n - 1.0).powi(2) + 4.0 * m / boundary;
    let discount = (-dividend_yield * years).exp();
    match right {
        OptionRight::Call => {
            let q2 = (-(n - 1.0) + root.sqrt()) / 2.0;
            if !q2.is_finite() || q2 <= 0.0 {
                return Some(european);
            }
            let crossing = |at: f64| {
                let (d1, _) = d1_d2(at, strike, years, carry, volatility);
                at - strike
                    - european_price(right, at, strike, years, rate, dividend_yield, volatility)
                        .unwrap_or(european)
                    - (1.0 - discount * normal_cdf(d1)) * at / q2
            };
            let critical = critical_price(strike * (1.0 + 1.0e-9), strike * 2.0, crossing, true)?;
            if spot >= critical {
                return Some(spot - strike);
            }
            let (d1, _) = d1_d2(critical, strike, years, carry, volatility);
            let coefficient = (critical / q2) * (1.0 - discount * normal_cdf(d1));
            Some(european + coefficient * (spot / critical).powf(q2))
        }
        OptionRight::Put => {
            let q1 = (-(n - 1.0) - root.sqrt()) / 2.0;
            if !q1.is_finite() || q1 >= 0.0 {
                return Some(european);
            }
            let crossing = |at: f64| {
                let (d1, _) = d1_d2(at, strike, years, carry, volatility);
                strike
                    - at
                    - european_price(right, at, strike, years, rate, dividend_yield, volatility)
                        .unwrap_or(european)
                    + (1.0 - discount * normal_cdf(-d1)) * at / q1
            };
            let critical =
                critical_price(strike * 1.0e-8, strike * (1.0 - 1.0e-9), crossing, false)?;
            if spot <= critical {
                return Some(strike - spot);
            }
            let (d1, _) = d1_d2(critical, strike, years, carry, volatility);
            let coefficient = -(critical / q1) * (1.0 - discount * normal_cdf(-d1));
            Some(european + coefficient * (spot / critical).powf(q1))
        }
    }
}

/// The European price, without the greeks: what the American approximation is built on.
fn european_price(
    right: OptionRight,
    spot: f64,
    strike: f64,
    years: f64,
    rate: f64,
    dividend_yield: f64,
    volatility: f64,
) -> Option<f64> {
    inputs(spot, strike, years, rate, dividend_yield, volatility)?;
    let (d1, d2) = d1_d2(spot, strike, years, rate - dividend_yield, volatility);
    let discount_q = (-dividend_yield * years).exp();
    let discount_r = (-rate * years).exp();
    let price = match right {
        OptionRight::Call => {
            spot * discount_q * normal_cdf(d1) - strike * discount_r * normal_cdf(d2)
        }
        OptionRight::Put => {
            strike * discount_r * normal_cdf(-d2) - spot * discount_q * normal_cdf(-d1)
        }
    };
    price.is_finite().then_some(price)
}

/// The value an option is worth if it were exercised now.
fn intrinsic(right: OptionRight, spot: f64, strike: f64) -> f64 {
    match right {
        OptionRight::Call => (spot - strike).max(0.0),
        OptionRight::Put => (strike - spot).max(0.0),
    }
}

/// Whether the model can price a contract with these inputs.
fn inputs(
    spot: f64,
    strike: f64,
    years: f64,
    rate: f64,
    dividend_yield: f64,
    volatility: f64,
) -> Option<()> {
    let finite = spot.is_finite()
        && strike.is_finite()
        && years.is_finite()
        && rate.is_finite()
        && dividend_yield.is_finite()
        && volatility.is_finite();
    (finite && spot > 0.0 && strike > 0.0 && years > 0.0 && volatility > 0.0).then_some(())
}

/// A figure the page can show, or `None` for a derivative the model could not hold.
fn greeks(delta: f64, gamma: f64, theta: f64, vega: f64) -> Option<Greeks> {
    let finite = delta.is_finite() && gamma.is_finite() && theta.is_finite() && vega.is_finite();
    finite.then_some(Greeks {
        delta,
        gamma,
        theta,
        vega,
    })
}

/// Black-Scholes-Merton's `d1` and `d2` for a cost of carry: the rate less the dividend yield.
fn d1_d2(spot: f64, strike: f64, years: f64, carry: f64, volatility: f64) -> (f64, f64) {
    let root = volatility * years.sqrt();
    let d1 = ((spot / strike).ln() + (carry + 0.5 * volatility * volatility) * years) / root;
    (d1, d1 - root)
}

/// The price at which early exercise begins: a root of `crossing`, in `[low, high]`. A call's root
/// may lie above `high`, so `expand` grows the high end until the sign changes; a put's lies below
/// its strike, and a bracket without the root is no answer. `None` when no root is found, which
/// leaves the European price standing.
fn critical_price(low: f64, high: f64, crossing: impl Fn(f64) -> f64, expand: bool) -> Option<f64> {
    let at_low = crossing(low);
    if !at_low.is_finite() {
        return None;
    }
    let mut high = high;
    let mut at_high = crossing(high);
    let rounds = if expand { 60 } else { 1 };
    for _ in 0..rounds {
        if !at_high.is_finite() {
            return None;
        }
        if at_low == 0.0 {
            return Some(low);
        }
        if at_high == 0.0 {
            return Some(high);
        }
        if at_low.signum() != at_high.signum() {
            return bisect(low, at_low, high, crossing);
        }
        high *= 2.0;
        at_high = crossing(high);
    }
    None
}

/// Bisects a bracket whose ends have opposite signs.
fn bisect(
    mut low: f64,
    mut at_low: f64,
    mut high: f64,
    crossing: impl Fn(f64) -> f64,
) -> Option<f64> {
    let mut at_high = crossing(high);
    for _ in 0..200 {
        let middle = 0.5 * (low + high);
        let at_middle = crossing(middle);
        if !at_middle.is_finite() {
            return None;
        }
        if at_middle == 0.0 || (high - low) <= 1.0e-10 * (1.0 + high) {
            return Some(middle);
        }
        if at_low.signum() != at_middle.signum() {
            high = middle;
            at_high = at_middle;
        } else {
            low = middle;
            at_low = at_middle;
        }
    }
    at_high.is_finite().then_some(0.5 * (low + high))
}

/// The standard normal's density at `x`.
fn normal_pdf(x: f64) -> f64 {
    (-0.5 * x * x).exp() / (2.0 * std::f64::consts::PI).sqrt()
}

/// The standard normal's cumulative distribution at `x`, through an `erf` approximation (Abramowitz
/// and Stegun 7.1.26): an error under 1.5e-7, far below the third decimal the page writes.
fn normal_cdf(x: f64) -> f64 {
    0.5 * (1.0 + erf(x / std::f64::consts::SQRT_2))
}

/// The error function, to the approximation above.
fn erf(x: f64) -> f64 {
    let sign = if x < 0.0 { -1.0 } else { 1.0 };
    let x = x.abs();
    let t = 1.0 / (1.0 + 0.327_591_1 * x);
    let polynomial =
        (((((1.061_405_429 * t - 1.453_152_027) * t) + 1.421_413_741) * t - 0.284_496_736) * t
            + 0.254_829_592)
            * t;
    sign * (1.0 - polynomial * (-x * x).exp())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn european_put(spot: f64, strike: f64, years: f64, volatility: f64) -> Option<Greeks> {
        european(OptionRight::Put, spot, strike, years, 0.05, 0.0, volatility)
    }

    /// A textbook Black-Scholes contract: S 100, K 100, one year, 5%, 20%.
    #[test]
    fn the_european_greeks_are_black_scholes() {
        let call = european(OptionRight::Call, 100.0, 100.0, 1.0, 0.05, 0.0, 0.20).expect("a call");
        assert!((call.delta - 0.636_830_7).abs() < 1.0e-6, "{call:#?}");
        assert!((call.gamma - 0.018_762_0).abs() < 1.0e-6, "{call:#?}");
        assert!((call.vega - 0.375_240_3).abs() < 1.0e-6, "{call:#?}");
        assert!((call.theta - -0.017_571).abs() < 1.0e-5, "{call:#?}");

        let put = european_put(100.0, 100.0, 1.0, 0.20).expect("a put");
        assert!((put.delta - -0.363_169_3).abs() < 1.0e-6, "{put:#?}");
        assert!((put.gamma - 0.018_762_0).abs() < 1.0e-6, "{put:#?}");
        assert!((put.vega - 0.375_240_3).abs() < 1.0e-6, "{put:#?}");
        assert!((put.theta - -0.004_542).abs() < 1.0e-5, "{put:#?}");
    }

    /// The normal distribution's tail the model is built on.
    #[test]
    fn the_normal_distribution_is_accurate_enough_to_write() {
        for (x, expected) in [
            (-3.0, 0.001_349_898),
            (-1.0, 0.158_655_253),
            (0.0, 0.5),
            (1.0, 0.841_344_746),
            (3.0, 0.998_650_102),
        ] {
            assert!((normal_cdf(x) - expected).abs() < 2.0e-7, "{x}");
        }
        assert!((normal_pdf(0.0) - 0.398_942_280).abs() < 1.0e-9);
    }

    /// A call on a share that pays nothing is never exercised early: the American figure is the
    /// European one exactly.
    #[test]
    fn an_american_call_without_a_dividend_is_european() {
        let american =
            american(OptionRight::Call, 100.0, 100.0, 1.0, 0.05, 0.0, 0.20).expect("a call");
        let european =
            european(OptionRight::Call, 100.0, 100.0, 1.0, 0.05, 0.0, 0.20).expect("a call");
        assert_eq!(american, european);
    }

    /// An American put is worth at least its European self and at least exercising it now.
    #[test]
    fn an_american_put_is_never_below_europe() {
        for (spot, strike, years, volatility) in [
            (100.0, 100.0, 1.0, 0.20),
            (100.0, 110.0, 0.5, 0.25),
            (100.0, 90.0, 0.25, 0.30),
            (100.0, 150.0, 0.1, 0.40),
        ] {
            let american = american(OptionRight::Put, spot, strike, years, 0.05, 0.0, volatility)
                .expect("an American put");
            let european = european_put(spot, strike, years, volatility).expect("a European put");
            let european_value =
                european_price(OptionRight::Put, spot, strike, years, 0.05, 0.0, volatility)
                    .expect("a price");
            let american_value =
                american_price(OptionRight::Put, spot, strike, years, 0.05, 0.0, volatility)
                    .expect("a price");
            assert!(
                american_value >= european_value - 1.0e-9,
                "{american_value} < {european_value} at {spot}/{strike}/{years}/{volatility}"
            );
            assert!(
                american_value >= (strike - spot).max(0.0) - 1.0e-9,
                "below the intrinsic value"
            );
            assert!(american.delta.is_finite() && european.delta.is_finite());
        }
    }

    /// Barone-Adesi and Whaley's price against a binomial tree's: the approximation the page uses,
    /// checked where the early-exercise premium is real.
    #[test]
    fn the_american_price_matches_a_binomial_tree() {
        for (spot, strike, years, volatility) in [
            (100.0, 100.0, 1.0, 0.20),
            (100.0, 110.0, 0.5, 0.25),
            (100.0, 90.0, 0.25, 0.30),
            (100.0, 150.0, 0.1, 0.40),
        ] {
            let model =
                american_price(OptionRight::Put, spot, strike, years, 0.05, 0.0, volatility)
                    .expect("a price");
            let tree = binomial(
                OptionRight::Put,
                spot,
                strike,
                years,
                0.05,
                0.0,
                volatility,
                2_000,
            );
            let tolerance = 0.01 * tree.abs().max(1.0);
            assert!(
                (model - tree).abs() <= tolerance,
                "model {model}, tree {tree} at {spot}/{strike}/{years}/{volatility}"
            );
        }
    }

    /// A call whose share pays a dividend may be exercised early: its American price is above the
    /// European one, and matches the binomial tree's as the put's does.
    #[test]
    fn an_american_call_with_a_dividend_earns_its_early_exercise() {
        for (spot, strike, years, volatility) in [
            (100.0, 100.0, 1.0, 0.20),
            (100.0, 90.0, 0.5, 0.30),
            (100.0, 110.0, 0.25, 0.25),
        ] {
            let model = american_price(
                OptionRight::Call,
                spot,
                strike,
                years,
                0.05,
                0.03,
                volatility,
            )
            .expect("a price");
            let european = european_price(
                OptionRight::Call,
                spot,
                strike,
                years,
                0.05,
                0.03,
                volatility,
            )
            .expect("a price");
            let tree = binomial(
                OptionRight::Call,
                spot,
                strike,
                years,
                0.05,
                0.03,
                volatility,
                2_000,
            );
            assert!(
                model >= european - 1.0e-9,
                "{model} < {european} at {spot}/{strike}/{years}/{volatility}"
            );
            let tolerance = 0.01 * tree.abs().max(1.0);
            assert!(
                (model - tree).abs() <= tolerance,
                "model {model}, tree {tree} at {spot}/{strike}/{years}/{volatility}"
            );
            let greeks = american(
                OptionRight::Call,
                spot,
                strike,
                years,
                0.05,
                0.03,
                volatility,
            )
            .expect("greeks");
            assert!(greeks.delta.is_finite(), "{greeks:#?}");
        }
    }

    /// The greeks of an American put are the derivatives of its price: delta and gamma by the
    /// underlying's steps, theta by a day, vega by a point of volatility.
    #[test]
    fn the_american_greeks_derive_from_its_price() {
        let (spot, strike, years, rate, dividend, volatility) =
            (100.0, 105.0, 0.5, 0.05, 0.0, 0.25);
        let price = |spot: f64, years: f64, volatility: f64| {
            american_price(
                OptionRight::Put,
                spot,
                strike,
                years,
                rate,
                dividend,
                volatility,
            )
            .expect("a price")
        };
        let model = american(
            OptionRight::Put,
            spot,
            strike,
            years,
            rate,
            dividend,
            volatility,
        )
        .expect("greeks");
        let step = 1.0e-3;
        assert!(
            ((price(spot + step, years, volatility) - price(spot - step, years, volatility))
                / (2.0 * step)
                - model.delta)
                .abs()
                < 1.0e-3
        );
        assert!(
            ((price(spot, years - 1.0 / DAYS, volatility) - price(spot, years, volatility))
                - model.theta)
                .abs()
                < 1.0e-6
        );
        assert!(
            ((price(spot, years, volatility + 0.01) - price(spot, years, volatility - 0.01)) / 2.0
                - model.vega)
                .abs()
                < 1.0e-6
        );
    }

    /// Deep in the money a put is exercised: its delta is the share's, and its other figures fade.
    #[test]
    fn a_deep_in_the_money_put_behaves_like_the_share_it_sells() {
        let greeks =
            american(OptionRight::Put, 50.0, 100.0, 0.05, 0.05, 0.0, 0.20).expect("greeks");
        assert!((greeks.delta + 1.0).abs() < 0.02, "{greeks:#?}");
        assert!(greeks.gamma.abs() < 0.01, "{greeks:#?}");
        assert!(greeks.theta.abs() < 0.01, "{greeks:#?}");
    }

    /// Inputs the model cannot price are refused rather than guessed.
    #[test]
    fn a_contract_the_model_cannot_price_has_no_greeks() {
        for (spot, strike, years, volatility) in [
            (0.0, 100.0, 1.0, 0.2),
            (100.0, 0.0, 1.0, 0.2),
            (100.0, 100.0, 0.0, 0.2),
            (100.0, 100.0, -1.0, 0.2),
            (100.0, 100.0, 1.0, 0.0),
            (f64::NAN, 100.0, 1.0, 0.2),
            (100.0, f64::INFINITY, 1.0, 0.2),
        ] {
            assert_eq!(
                american(OptionRight::Put, spot, strike, years, 0.05, 0.0, volatility),
                None,
                "{spot}/{strike}/{years}/{volatility}"
            );
        }
    }

    /// A contract with one day left loses its whole model value in that day, down to what
    /// exercising it would pay.
    #[test]
    fn one_day_left_decays_to_the_intrinsic_value() {
        for (spot, intrinsic) in [(105.0, 0.0), (95.0, 5.0)] {
            let greeks = american(OptionRight::Put, spot, 100.0, 1.0 / DAYS, 0.05, 0.0, 0.20)
                .expect("greeks");
            let price = american_price(OptionRight::Put, spot, 100.0, 1.0 / DAYS, 0.05, 0.0, 0.20)
                .expect("a price");
            assert!((greeks.theta - (intrinsic - price)).abs() < 1.0e-9);
            assert!(greeks.theta <= 0.0, "{spot}: {greeks:#?}");
        }
    }

    /// A Cox-Ross-Rubinstein tree, only for the tests to check the approximation against.
    fn binomial(
        right: OptionRight,
        spot: f64,
        strike: f64,
        years: f64,
        rate: f64,
        dividend_yield: f64,
        volatility: f64,
        steps: usize,
    ) -> f64 {
        let dt = years / steps as f64;
        let up = (volatility * dt.sqrt()).exp();
        let down = 1.0 / up;
        let growth = ((rate - dividend_yield) * dt).exp();
        let probability = (growth - down) / (up - down);
        let discount = (-rate * dt).exp();
        let mut values: Vec<f64> = (0..=steps)
            .map(|i| {
                let at = spot * down.powi((steps - i) as i32) * up.powi(i as i32);
                intrinsic(right, at, strike)
            })
            .collect();
        for step in (0..steps).rev() {
            for i in 0..=step {
                let held =
                    discount * (probability * values[i + 1] + (1.0 - probability) * values[i]);
                let at = spot * down.powi((step - i) as i32) * up.powi(i as i32);
                values[i] = held.max(intrinsic(right, at, strike));
            }
        }
        values[0]
    }
}
