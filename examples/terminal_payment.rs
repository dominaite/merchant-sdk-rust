//! Starts a card payment on a terminal from a register, then waits for the result.
//!
//! ```sh
//! export DOMINAITE_TERMINAL_KEY_ID=dmk_...
//! export DOMINAITE_TERMINAL_SECRET=dms_...
//! export DOMINAITE_BASE_URL=https://api.staging.dominaite.com/payments
//! cargo run --example terminal_payment -- <tid> <amount in minor units> <currency>
//! ```
//!
//! DOMINAITE_BASE_URL is required. The key must hold the `terminal-payments` scope.

// Every error keeps its raw body inline, like the crate's own functions.
#![allow(clippy::result_large_err)]

use std::env;

use dominaite::{
    terminal_payment_status, Client, Error, IdempotencyKey, TerminalPaymentRequest,
    WaitForTerminalPaymentOptions,
};

fn main() {
    let key_id = env::var("DOMINAITE_TERMINAL_KEY_ID").unwrap_or_default();
    let secret = env::var("DOMINAITE_TERMINAL_SECRET").unwrap_or_default();
    let base_url = env::var("DOMINAITE_BASE_URL").unwrap_or_default();
    let args: Vec<String> = env::args().skip(1).collect();
    let amount = args.get(1).and_then(|text| text.parse::<i64>().ok());
    let (Some(tid), Some(amount), Some(currency)) = (args.first(), amount, args.get(2)) else {
        eprintln!("Usage: terminal_payment <tid> <amount in minor units> <currency>");
        std::process::exit(2);
    };
    if key_id.is_empty() || secret.is_empty() || base_url.is_empty() {
        eprintln!(
            "Set DOMINAITE_TERMINAL_KEY_ID, DOMINAITE_TERMINAL_SECRET and DOMINAITE_BASE_URL."
        );
        std::process::exit(2);
    }

    if let Err(error) = run(&key_id, &secret, &base_url, tid, amount, currency) {
        match error.code() {
            Some(code) => eprintln!("refused: {code}: {error}"),
            None => eprintln!("failed: {error}"),
        }
        std::process::exit(1);
    }
}

fn run(
    key_id: &str,
    secret: &str,
    base_url: &str,
    tid: &str,
    amount: i64,
    currency: &str,
) -> Result<(), Error> {
    let client = Client::new(key_id, secret, base_url)?;
    let receipt = format!(
        "smoke-{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|elapsed| elapsed.as_secs())
            .unwrap_or(0)
    );
    // The order id carries the attempt: -a1 is attempt 1 of this sale, a new attempt is -a2.
    let key = IdempotencyKey::for_order("terminal", &format!("{receipt}-a1"), amount, currency)?;
    let payment = client.create_terminal_payment(
        &TerminalPaymentRequest::new(tid, amount, currency, key).reference(&receipt),
    )?;
    println!("started: {} {}", payment.id, payment.status);

    let result =
        client.wait_for_terminal_payment(&payment.id, &WaitForTerminalPaymentOptions::default())?;
    println!("final status: {}", result.status);
    if let Some(transaction) = &result.transaction {
        println!("payment record: {transaction:?}");
    }
    if result.status == terminal_payment_status::UNKNOWN {
        println!("The card may be charged. Do not charge again. Read the payment again later.");
    }
    Ok(())
}
