# dominaite

Server-side Rust client for the Dominaite merchant API. One call from your backend opens a
hosted checkout session; a two-line script tag renders the payment widget on your page. Card
details go straight from your customer's browser into the payment widget - they never touch
your server, which keeps your PCI scope minimal (SAQ A).

Rust 1.85 or newer, edition 2021. Five dependencies, all small and well-audited:
`hmac`, `sha2`, `hex` (RustCrypto), `serde` + `serde_json`, and `ureq` for HTTP. The client is
synchronous - no async runtime is pulled in.

## Install

Publishing to crates.io is a pending owner decision, the same as the other Dominaite SDKs went
through. A git dependency works today:

```toml
[dependencies]
dominaite = { git = "https://github.com/dominaite/merchant-sdk-rust", tag = "v0.8.0" }
```

To work on the SDK itself:

```sh
cd dominaite-rust-sdk
cargo test          # includes the offline signing and webhook vectors
cargo clippy -- -D warnings
```

## Credentials

You get two values from the Dominaite dashboard, **Website integration** tab, when you generate
an API key (shown once - store them like passwords):

- `dmk_...` - your API key id. Identifies you; not secret by itself.
- `dms_...` - your API secret. Server-side only: environment variable or a config file outside
  the web root. Never in a browser, never in git, never in logs.

Every request is signed with the secret (HMAC-SHA256) and timestamped. Keep your server clock
on NTP - signatures older than 5 minutes are rejected with `TIMESTAMP_OUT_OF_RANGE`.

If the key has an IP allowlist, calls from anywhere else fail with `IP_NOT_ALLOWED`. The
allowlist is managed on the same dashboard tab.

### Key scopes

Each key holds one or more scopes. A route answers only a key that holds its scope:

| Scope | What the key can call |
|---|---|
| `payments` | Checkout sessions and status reads, stored card charges and revokes, refunds, plans and agreements. |
| `transactions:read` | `list_transactions`. |
| `webhooks:manage` | `create_webhook_endpoint`, `list_webhook_endpoints` and `delete_webhook_endpoint`. |
| `terminal-payments` | `create_terminal_payment`, `get_terminal_payment` and `wait_for_terminal_payment`. A register key (terminal key) holds this scope alone, and can also call `ping`, `get_integration_contract` and the three refund methods. See [Register payments](#register-payments-terminal-payments). |

A key holds `payments` alone, or one or both of the reporting scopes. A terminal key holds
`terminal-payments` alone. Besides the three terminal payment methods, it can call `ping`,
`get_integration_contract` and the three refund methods. Every other route answers it 403
`INSUFFICIENT_SCOPE`. A key with
`transactions:read` or `webhooks:manage` is a reporting key: a second key, next to your payments
key. A reporting key is for the whole account, and it cannot be bound to a storefront. A key
issued without scopes holds `payments`. The scopes of a key are fixed when it is issued. Every
key can call `ping` and `get_integration_contract`.

A payments key always gets HTTP 403 `INSUFFICIENT_SCOPE` on `list_transactions` and the three
webhook endpoint methods. If your dashboard has no reporting key section, ask us (Dominaite
support) for the key. An endpoint that you set on the dashboard's **Webhooks** tab needs no key.

A call with a key that does not hold the scope fails with `Error::Forbidden`, code
`INSUFFICIENT_SCOPE` (HTTP 403). Nothing was created. Use a key that holds the scope.

## What we switch on for your account

Every merchant with a payments key can use checkout sessions, `save_card`, the status read,
`ping`, refunds, plans, agreements and `revoke_payment_method`. We switch the first five items
below on for your account: ask us (Dominaite support). An Owner or Admin of your account switches
terminal payments on per location. The last item is a second key.

| Item | Without it |
|---|---|
| [Stored-card charges](#stored-payment-methods-recurring) | `charge_payment_method` answers HTTP 503 with code `PAYMENT_METHOD_CHARGES_DISABLED`. |
| [Subscription sessions](#subscriptions) | `create_checkout_session` with an `agreement_id` answers `success: false` with code `SUBSCRIPTIONS_NOT_ENABLED`. |
| [Scheduled charges](#subscriptions) | The platform runs no scheduled charge and no retry, even when the subscription session works. |
| [Verify-only sessions](#save-a-card-without-a-payment) | `create_checkout_session` with `verify_only(true)` answers HTTP 403 with code `VERIFY_ONLY_NOT_ENABLED`. |
| [Card fields](#card-fields) | `create_checkout_session` with `Integration::Fields` answers HTTP 400 with code `INVALID_SELECTION`. |
| [Terminal payments](#register-payments-terminal-payments): an Owner or Admin of your account switches them on per location, in the location's settings. | `create_terminal_payment` answers 403 `TERMINAL_PAYMENTS_NOT_ENABLED`, returned as `Error::Forbidden`. |
| [Reporting key](#key-scopes) | A payments key always gets HTTP 403 `INSUFFICIENT_SCOPE` on `list_transactions` and the webhook endpoint methods. |

## Quickstart (zero to a signed session against dev)

Everything below is copy-paste. It assumes an empty directory and nothing installed.

```sh
cargo new my-checkout && cd my-checkout
cargo add --git https://github.com/dominaite/merchant-sdk-rust --tag v0.8.0 dominaite
```

Set your credentials and the environment you are pointing at:

```sh
export DOMINAITE_KEY_ID=dmk_...      # Website integration tab
export DOMINAITE_SECRET=dms_...      # shown once when you generated the key
# Required. The SDK has no default base URL.
export DOMINAITE_BASE_URL=https://api.staging.dominaite.com/payments   # sandbox
# export DOMINAITE_BASE_URL=https://api.dominaite.com/payments         # production
```

`DOMINAITE_BASE_URL` is required. Use `https://api.staging.dominaite.com/payments` for the
sandbox or `https://api.dominaite.com/payments` for production. The constants
`dominaite::SANDBOX_BASE_URL` and `dominaite::PRODUCTION_BASE_URL` hold the same two values.

`DEFAULT_BASE_URL` is removed in 0.6.0. Use `PRODUCTION_BASE_URL`.

A dev key against production is a guaranteed `INVALID_API_KEY`: keys are issued per
environment.

`src/main.rs`:

```rust
use dominaite::{CheckoutSessionRequest, Client, Customer, Error, IdempotencyKey};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let client = Client::new(
        std::env::var("DOMINAITE_KEY_ID")?,
        std::env::var("DOMINAITE_SECRET")?,
        // Required. A missing or blank value fails here with Error::Validation.
        std::env::var("DOMINAITE_BASE_URL")?,
    )?;

    // First live call: proves key, secret, signing and clock without creating anything.
    let ping = client.ping()?;
    println!("merchant {}, clock skew {}s", ping.merchant_id, ping.clock_skew_seconds);

    // The key belongs to the order, not to the request: a reload or the back button
    // replays this session instead of opening a second one, and a changed amount
    // gets a new key. The scope keeps your deployments apart (a short hash of your
    // shop's public URL works well).
    let key = IdempotencyKey::for_order("shop-a1b2c3d4", "order-1042", 2500, "EUR")?;

    let request = CheckoutSessionRequest::new(2500, "EUR", "order-1042", key) // 2500 = 25.00 EUR
        .customer(
            // Pass everything you already know - prefilled fields are hidden from the
            // payer, so the checkout form stays short.
            Customer::new()
                .first_name("Ana")
                .last_name("Kirova")
                .email("ana@example.com"),
            // Billing address too, when your checkout already has it: .address(),
            // .city(), .postal_code() and .state() (US, Canada and Australia only).
        )
        .language("bg")
        .theme("dark");

    match client.create_checkout_session(&request) {
        Ok(session) => {
            // Store session.transaction_id against your order, then hand cashier_key +
            // cashier_token to the page that renders the widget.
            println!("{} {}", session.cashier_key, session.cashier_token);
        }
        // Machine-readable: codes are listed below.
        Err(Error::Refusal { code, .. }) => println!("Payment unavailable: {code}"),
        // Network blip - safe to retry with the same idempotency key.
        Err(Error::Transport { .. }) => println!("Payment temporarily unavailable"),
        Err(error) => return Err(error.into()),
    }

    Ok(())
}
```

```sh
cargo run
```

Render the widget with the two cashier values:

```html
<div id="checkout">
  <script src="https://bp-checkout.dominaite.com/v2/launcher"
          data-cashier-key="CASHIER_KEY_FROM_SESSION"
          data-cashier-token="CASHIER_TOKEN_FROM_SESSION"></script>
</div>
```

The launcher renders the form where the script tag sits, so keep the script inside your
container. `cashier_key` and `cashier_token` are per-payment session values, not credentials -
but HTML-escape them when you template them into the page.

A runnable version of the above is in `examples/create_session.rs`, using the same three
environment variables:

```sh
cargo run --example create_session
```

### Then find out whether it got paid

Opening the session is half the integration. The widget runs in your customer's browser, so
your server does not learn the outcome from the call above - something has to tell it.

Register a webhook endpoint, verify every delivery with `verify_webhook`, and fulfil the order
when `payment.succeeded` arrives. See [Webhooks](#webhooks) for the endpoint setup, the
signature check and the delivery rules. If you cannot receive inbound requests yet, poll
`get_status` instead and move to webhooks when you can.

Either way, keep a reconciliation sweep. Webhooks are the fast path, not the guarantee.

So the whole integration is four pieces: the session call, the script tag, verified webhooks
for confirmation, and your domain bound to your checkout by Dominaite during onboarding.

## Verify your signing before your first live call

Run `cargo test` before you touch the live API. The SDK signs for you, but the recipe is pinned
by two offline known-answer vectors shared with the gateway and the dashboard, and the suite
reproduces both byte-for-byte. If either fails, nothing else matters - every live call will come
back `INVALID_SIGNATURE`.

`tests/webhooks.rs` pins the other direction the same way: the canonical cross-SDK webhook
vector, plus a tampered body, a wrong secret, a stale timestamp and a batch of malformed
headers. That vector is byte-identical across every Dominaite SDK, so a failure there means
your build disagrees with the gateway about the scheme itself.

`sign_request` is public so you can pin the recipe in your own suite, or debug an
`INVALID_SIGNATURE` without reading this crate's source:

```rust
let signature = dominaite::sign_request(dominaite::SignRequest {
    secret: "dms_...",
    timestamp: "1755302400",                                // unix SECONDS
    method: "POST",
    path: "/merchant-api/checkout/sessions",                 // path only, no host
    idempotency_key: "00000000-0000-4000-8000-000000000001", // "" for GET
    body: r#"{"amount":2500,"currency":"EUR","orderReference":"order-1042"}"#, // "" for GET
});
// "8f5fba0b29a8eea81b76a0e6d7119e79ec68f586910f77713b045652e5ce9b74"
```

The signed payload is five lines:
`"{timestamp}\n{METHOD}\n{path}\n{idempotency_key}\n{sha256hex(body)}"`, signed as lowercase hex
HMAC-SHA256 with your secret, UTF-8 throughout. Two things to get right:

- GET signs an EMPTY idempotency key and an EMPTY body, and sends no `Idempotency-Key` header.
  The payload is still five lines.
- The signed path NEVER includes the base URL's own prefix. On production you POST to
  `https://api.dominaite.com/payments/merchant-api/checkout/sessions` but you sign
  `/merchant-api/checkout/sessions`.

## Ping before your first mint

```rust
let ping = client.ping()?;
```

`ping` is a GET that creates nothing and reads nothing. It returns `pong`, your `merchant_id`,
`server_time`, `server_unix_time` and `clock_skew_seconds` (server time minus your
`X-Timestamp`). If the absolute skew creeps toward 300, fix NTP now - requests start failing at
300.

Only after ping returns should you mint your first session. A 401 there means key id, secret, or
signing; a 503 means retry later. Never both at once.

## Client options

`Client::new(key_id, secret, base_url)` gives you a client on `base_url` with a 45s timeout.
`Client::builder(key_id, secret)` takes more:

| Method | What |
|---|---|
| `.base_url(url)` | Required. `dominaite::SANDBOX_BASE_URL` (`https://api.staging.dominaite.com/payments`), `dominaite::PRODUCTION_BASE_URL` (`https://api.dominaite.com/payments`) or your own `https://` value. `.build()` returns `Error::Validation` when it is missing, empty or whitespace-only. |
| `.timeout(d)` | Timeout of one attempt. Defaults to 45s (serverless cold starts can take 10+s). With retries on, one call can take up to (max retries + 1) x timeout, plus the waits between attempts. |
| `.max_retries(n)` | How many times a call that is safe to replay is retried. Defaults to 2; 0 turns retries off. See [Retries and double-charges](#retries-and-double-charges). |
| `.retry_sleep(f)` / `.retry_random(f)` | Replace the wait between attempts (default `std::thread::sleep`) and the random number in `[0, 1)` behind the jitter. For tests. |
| `.agent(a)` | Your own `ureq::Agent`: proxy-aware transport, custom TLS, a test double. Replaces `.timeout(d)`. Redirects stay off regardless of how the agent is configured: the SDK forces `max_redirects(0)` on every request, so signed headers never cross to another host. |
| `.user_agent(s)` | Appends your identifier to the SDK's User-Agent, which helps when support reads the access logs. The User-Agent is `dominaite-rust/<version> (rust <rustc version>)`, then a space and your suffix. A suffix with a control character fails `.build()` with `Error::Validation`. |
| `.on_warning(f)` | Receives the SDK's warnings. See [Logging and warnings](#logging-and-warnings). |
| `.on_debug(f)` | Turns on the debug log, one line per request. Off by default. |

`Client` is `Clone` and cheap to clone; one per process is the normal shape. A clone shares the
hooks.

## Logging and warnings

The SDK has two optional hooks. Each takes a closure that gets one line of text.

```rust
let client = dominaite::Client::builder(key_id, secret)
    .base_url(dominaite::SANDBOX_BASE_URL)
    .on_warning(|message| eprintln!("warning: {message}"))
    .on_debug(|line| eprintln!("{line}"))
    .build()?;
```

- `.on_warning(f)` gets three kinds of warning: a `Dominaite-Sdk-Notice` from the API, a retry
  (`dominaite-rust: retrying POST /merchant-api/checkout/sessions after HTTP 503 (attempt 2 of 3)`),
  and a ping clock skew over 60 seconds. Without the
  hook, warnings go nowhere, because a library must not write to your stderr. Forward them to
  your logger.
- `.on_debug(f)` is off by default. With it, every HTTP request writes one line: the method,
  the signed path without the query string, the HTTP status (`error` when nothing came back),
  the time in milliseconds, the request id the API answered with (the `Dominaite-Request-Id`
  header, else `metadata.requestId` in the body), and the idempotency key when the request
  sent one. A retried call writes one line per attempt:
  `dominaite-rust: POST /merchant-api/checkout/sessions 201 84ms request_id=<id> idempotency_key=<key>`.
  Give the request id to Dominaite support to find the call.
- No line ever holds the secret, the signature, a cashier token, a request or response body,
  or a query string.
- A panic in a hook is caught and dropped, so a broken logger cannot fail a payment call.

When your SDK version is deprecated, every API response carries a `Dominaite-Sdk-Notice` header,
on errors as well. The client warns once per distinct header value:
`dominaite-rust 0.6.0 is deprecated; upgrade to 0.7.0 (sunset 2027-01-31). <info URL>`. An
API that sends no header changes nothing.

## Amounts are minor units

`amount` is always an integer in the currency's minor unit: `2500` is 25.00 EUR. The field is an
`i64`, so a float will not compile; non-positive values are rejected before anything reaches the
network. The amount is locked server-side - what you pass here is what gets charged, and nothing
in the browser can change it. Compute it from your own catalog, never from the request body your
page sent you.

The minor unit depends on the currency, and it is the gateway's minor unit that counts. EUR,
USD, GBP, CAD, AUD, CHF, BGN, RON, PLN, CZK, SEK, DKK, NOK and the other two-decimal currencies
have two decimals, JPY and HUF none, BHD and KWD three. HUF is the trap: ISO 4217 lists two
decimals, but the gateway charges whole forints, so 1500 HUF is `1500`, not `150000`.
`to_minor_units` converts a decimal string for you:

```rust
use dominaite::to_minor_units;

let amount = to_minor_units("0.30", "EUR")?;  // 30
let amount = to_minor_units("1500", "HUF")?;  // 1500
let amount = to_minor_units("1.250", "KWD")?; // 1250
```

It parses the string and never goes through a float, so `"0.30"` is always 30 and never 29.
Feed it the decimal your catalog or database already holds, not the result of float
arithmetic. It is strict: more decimal places than the currency has is `Error::Validation`
even when they are zeros (`"25.000"` EUR), and so are signs, exponents, thousands separators
and unknown currencies; do your own rounding first. ISK, KRW, OMR, JOD and TND are refused as
not supported, because ISO 4217 and the gateway disagree on their decimals and a guess would
be off by 10x or 100x. `currency_exponent` answers the exponent alone.

## Retries and double-charges

Every `create_checkout_session` and `charge_payment_method` call takes an idempotency key, and
the SDK never makes one up: `CheckoutSessionRequest::new` and `ChargeRequest::new` will not
compile without an `IdempotencyKey`. Retrying with the same key never opens a second payment -
on a timeout, retry with the same key rather than generating a new one.

Derive the key from the order with `IdempotencyKey::for_order(scope, order_id, amount_minor,
currency)`, which builds `{scope}-{orderId}-{amountMinor}-{CURRENCY}`:

- Same order, same amount: same key. A page reload or the back button replays the session
  already open for the order instead of opening a second one.
- Changed amount or currency: new key. A re-priced order never reuses the session opened for
  the old total (that replay would be refused with `IDEMPOTENCY_KEY_REUSED`).
- `scope` keeps deployments that share one merchant apart. A staging and a production shop
  that both number orders from 1001 would otherwise collide.

If you already derive keys your own way, wrap them with `IdempotencyKey::new(key)`. A key is 1
to 100 characters of visible ASCII (`!` through `~`: no spaces, no control characters, no
non-Latin letters), and both constructors return `Error::Validation` for anything else, before
anything is sent. That includes an order id with a space in it passed to `for_order`.

What a replayed key gets back depends on where the first attempt is:

- Still open and unexpired, same amount and currency: the ORIGINAL session, as an ordinary
  `Ok` with the same `transaction_id`, `cashier_key` and `cashier_token`. This is what makes a
  reload, the back button, or a retry after a lost response safe: you render the same widget
  again.
- Paid, failed, or sent with a different amount, currency or `save_card`: HTTP 200 with
  `success: false` and a replay code, which arrives as `Error::Refusal` (`ALREADY_PROCESSED`,
  `PRIOR_ATTEMPT_FAILED`, `IDEMPOTENCY_KEY_REUSED`).
- Open, but its session cannot be handed back right now (a concurrent create still writing it,
  or an expired one the gateway could not replace yet): `DUPLICATE_REQUEST`. Send the same key
  again shortly.

When a refusal names a transaction id, read it back with `get_status` to find out what the
earlier attempt did; see [Recovering from a replay refusal](#recovering-from-a-replay-refusal).

### The client retries for you

The client retries a call that is safe to replay, with one policy for every route:

- **Which calls:** every GET, and every POST that carries an idempotency key (checkout session,
  charge, refund, terminal payment, plan, agreement). Every attempt sends the same key and the same body, so a
  request that did land is replayed, never repeated. Webhook endpoint create is never retried:
  the API keeps its first answer without the signing secret, so a replay after a lost answer
  comes back with no secret. After a timeout, send the create again yourself with the same key.
  If the answer has no secret, delete that endpoint and create it again with a new key. PATCH
  and DELETE are never retried.
- **Which answers:** a transport failure (network error, timeout), a 5xx, and
  `PAYMENT_PROCESSING_UNAVAILABLE` in both its forms (the 503 and the checkout's HTTP 200
  refusal). Never a 429: the client returns `Error::RateLimited` with `retry_after_seconds` at
  once. Never a refusal, a 4xx or an authentication failure: they will not change. A charge
  that answers `CHARGE_OUTCOME_UNKNOWN` or `CHARGE_FAILED` is not resent either; read the
  charge back instead. Nor is a charge that answers `PAYMENT_METHOD_CHARGES_DISABLED`: it stays
  until stored-card charges are switched on for your account, which takes hours or days. A
  terminal payment create that answers `IDENTITY_UNAVAILABLE` (503) is not resent either: the
  request was cancelled and a retry needs a new key. `SERVICE_UNAVAILABLE` (503) is retried with
  the same key, and a 409 such as `TERMINAL_BUSY` never is.
- **How often:** `.max_retries(n)` on the builder, default 2, so one call sends at most 3
  requests. `.max_retries(0)` turns retries off.
- **How long:** before retry n (counted from 0), the client waits a random time between 0 and
  min(8 s, 500 ms x 2^n). Each retry goes to the `.on_warning(f)` hook.
- **Timeout:** `.timeout(d)` applies to each attempt, not to the whole call. One call can take
  up to (max retries + 1) x timeout, plus the waits. With the defaults that is 3 x 45 s plus up
  to 1.5 s.

When an error comes back, the retries already ran out. Retry later yourself, always with the
**same** idempotency key.

```rust
let client = dominaite::Client::builder(key_id, secret)
    .base_url(dominaite::SANDBOX_BASE_URL)
    .max_retries(3)
    .build()?;
```

`create_checkout_session_with_retry` is deprecated. `create_checkout_session` now retries on its
own under the same rules. The wrapper still works: it runs the same loop with `attempts - 1`
retries and its own `base_delay`, whatever `.max_retries(n)` says.

## Sessions expire

A session is valid for about 2 hours. If the payer comes back later, create a new one. Before
re-rendering the widget for a stored session, read the status first: a completed session's
widget shows "session is closed or expired", which reads as an error to someone who just paid.

## Card fields

Card fields put the card form in your own page instead of the hosted widget. They are enabled
per merchant on request: ask Dominaite support. On an account without them,
`Integration::Fields` is an `Error::Api` with HTTP status 400 and code `INVALID_SELECTION`.

Ask for them when you create the session:

```rust
use dominaite::Integration;

let request = CheckoutSessionRequest::new(2500, "EUR", "order-1042", key)
    .integration(Integration::Fields); // not set = Integration::Widget
let session = client.create_checkout_session(&request)?;
```

`session.integration` echoes what the session was created for. A fields session also carries
`client_secret`, the browser credential for that one session. Hand `transaction_id`,
`integration`, `cashier_key`, `cashier_token` and `client_secret` to the payment page, escaped
like any templated value, and never log the secret. The integration is part of the idempotency
identity: the same key with a different integration is `IDEMPOTENCY_KEY_REUSED`.

```html
<div id="checkout"></div>
<script src="https://pay.dominaite.com/v1/checkout.js"></script>
<script>
  const checkout = Dominaite.checkout({
    transactionId: "TRANSACTION_ID_FROM_SESSION",
    integration: "fields",
    cashierKey: "CASHIER_KEY_FROM_SESSION",
    cashierToken: "CASHIER_TOKEN_FROM_SESSION",
    clientSecret: "CLIENT_SECRET_FROM_SESSION",
  })
  checkout.on("success", () => { /* show the thank-you screen */ })
  checkout.mount("#checkout")
</script>
```

Browser events are for the payer's screen only. Mark the order paid only from the
`payment.succeeded` webhook or a `get_status` read, exactly as with the widget.

## Skip payer fields

The widget asks the payer for the fields you did not send in `customer`. To leave some out, list
them with `skip_payer_fields`. The values are `SkipPayerField::FirstName`, `LastName`, `Phone`,
`Address`, `City`, `PostalCode` and `State`. Fields you do send are hidden anyway, so list only
the ones you do not have.

```rust
use dominaite::SkipPayerField;

let request = CheckoutSessionRequest::new(2500, "EUR", "order-1042", key)
    .customer(Customer::new().email("ana@example.com"))
    .skip_payer_fields(SkipPayerField::ALL);
```

Email cannot be skipped on a card payment: send `customer.email`, or the widget asks for it.
With all seven listed and `customer.email` sent, the widget asks only for the card. This is for
the widget only; card fields never ask for these. An unset or empty list sends no field. The API
refuses any other value with 400 `INVALID_SELECTION`.

## Stored payment methods (recurring)

A session can ask the payer to save their card for later. Set `save_card(true)` on the request;
nothing else about the session changes, and a request without it sends the exact same bytes as
before (the flag is omitted, not sent as `false`).

```rust
let request = CheckoutSessionRequest::new(2500, "EUR", "order-1042", key).save_card(true);
let session = client.create_checkout_session(&request)?;
```

`save_card(true)` says the cardholder agreed on your page: the checkout's own save-card
checkbox is pre-ticked and hidden. `save_card(false)` makes a one-off payment and hides that
checkbox, so the payer is never offered card saving. Leave it unset for a one-off payment where
the checkout shows the checkbox. The gateway forces it on when you send an `agreement_id`.

Once that session is paid, `get_status` carries a `stored_payment_method`: an id, the brand,
the last four digits, the expiry and a status (`active`, `revoked`, `expired` or `retired`). A
`retired` card was stopped by the platform, `retired_reason` says why (`hard_decline`,
`chargeback` or `source_sale_reversed`), and it never becomes chargeable again. Persist the id
against your customer. The full card number never reaches the SDK, and the provider token
behind the id never leaves the gateway. `brand`, `last4` and the expiry are `Option`s: the
gateway omits them when the provider did not report them. This is not the gateway's
`paymentMethod` field (the string category of how the payer paid), which stays on `raw`.

```rust
let status = client.get_status(&session.transaction_id)?;
if let Some(method) = &status.stored_payment_method {
    if method.is_chargeable() {
        store_for_customer(customer_id, &method.id); // pm_...
    }
}
```

Charge the stored card later, off-session, with `charge_payment_method`. The call takes the
same amount, currency and order reference as a session, and an idempotency key that is required
and signed exactly like `create_checkout_session`. Derive it from what you are billing (the
subscription and its period), so a retried charge carries the same one.

Stored-card charges work only after we switch them on for your account. Until then,
`charge_payment_method` fails with `Error::Charge`, code `PAYMENT_METHOD_CHARGES_DISABLED` (HTTP
503). We also answer this code when we pause charges for a short time. The code is the same in
both cases, and nothing was charged. If we never switched stored-card charges on for your
account, a retry does not help: ask us (Dominaite support). If they are on, retry later with the
same idempotency key.

```rust
use dominaite::{charge_error_code, charge_status, decline_class, ChargeRequest, Error, IdempotencyKey};

let key = IdempotencyKey::new("sub-8817-2026-10")?;
match client.charge_payment_method(
    &method_id,
    &ChargeRequest::new(2500, "EUR", "order-1043", key).description("Monthly plan"),
) {
    Ok(charge) => match charge.status.as_str() {
        charge_status::SUCCEEDED => mark_paid(&charge.transaction_id),
        charge_status::PENDING => poll_later(&charge.transaction_id), // not terminal
        charge_status::CANCELLED => nothing_moved(),
        _ => match charge.decline_class.as_deref() {
            Some(decline_class::HARD) => stop_charging(&method_id),      // never retry
            Some(decline_class::SOFT_FUNDS) => retry_in_a_few_days(),
            Some(decline_class::SOFT_SCA_REQUIRED) => bring_the_payer_back(), // needs a session
            _ => retry_later(), // soft_other, a class added later, or no class
        },
    },
    Err(Error::Charge { code, transaction_id, .. }) => match code.as_str() {
        // The provider gave no verdict: the charge MAY have happened. Poll the
        // transaction (or wait for the webhook); never retry under a new key.
        charge_error_code::CHARGE_OUTCOME_UNKNOWN => poll_later(&transaction_id.unwrap()),
        charge_error_code::PAYMENT_METHOD_NOT_ACTIVE => ask_for_another_card(),
        // Nothing was charged; retry later with the SAME key.
        charge_error_code::DUPLICATE_REQUEST
        | charge_error_code::PAYMENT_PROCESSING_UNAVAILABLE => retry_later(),
        // Nothing was charged. Charges are off for your account, or paused for a short time.
        charge_error_code::PAYMENT_METHOD_CHARGES_DISABLED => charges_are_off(),
        _ => give_up(), // CHARGE_FAILED, IDEMPOTENCY_KEY_REUSED
    },
    Err(other) => return Err(other.into()),
}
```

`charge_payment_method` returns `Ok` for HTTP 201 and for HTTP 402 alike. A decline is a result,
not an error: the 402 charge has `status: "failed"`, a `decline_class` (`hard`, `soft_funds`,
`soft_sca_required` or `soft_other`) and the provider's `decline_code`. `decline_class` can be
`None`, for example when nobody declined the payment. `get_status` carries the latest class.
Never read `None` as `hard`. `is_paid()` and `is_terminal()` read the same way they do on a
session status; `pending` is the one status that is not terminal.

`Error::Charge` is the gateway answering with an error code instead of a charge: HTTP 409
(`PAYMENT_METHOD_NOT_ACTIVE`, `DUPLICATE_REQUEST`), 422 (`IDEMPOTENCY_KEY_REUSED`), 502
(`CHARGE_OUTCOME_UNKNOWN`, `CHARGE_FAILED`) or 503 (`PAYMENT_METHOD_CHARGES_DISABLED`,
`PAYMENT_PROCESSING_UNAVAILABLE`). The variant keeps the status, the code, the message, and the
charge row when the gateway attached one (always for `CHARGE_OUTCOME_UNKNOWN`, whose
`transaction_id` is what you poll). A coded 404 is a charge error too: `PAYMENT_METHOD_NOT_FOUND`
is a method id that is not yours, and `AGREEMENT_NOT_FOUND` an agreement id that is not. Any
other 5xx (an HTML page from a proxy, a 500) stays `Error::Transport`. The client retries a
charge after a transport failure, a 5xx or `PAYMENT_PROCESSING_UNAVAILABLE`, with the same key;
it never resends `CHARGE_OUTCOME_UNKNOWN` or `CHARGE_FAILED`.

`revoke_payment_method` drops the card: the gateway deletes the saved credential at the provider
and marks the method `revoked`, and any later charge on it is refused with
`PAYMENT_METHOD_NOT_ACTIVE`. It is a signed `DELETE` with an empty key and an empty body (the
same recipe as GET) and resolves on HTTP 204, again on an already revoked method. When the
gateway refuses, nothing changed and you get `Error::Revoke` with the code: `MERCHANT_API_UNAVAILABLE`
(503, retry later) or `UPSTREAM_CONTRACT_ERROR` (502, contact support with the id). A 404 is
the plain `Error::Api` with code `VALIDATION_ERROR`.

```rust
use dominaite::{revoke_error_code, Error};

match client.revoke_payment_method(&method_id) {
    Ok(()) => forget_for_customer(customer_id),
    Err(Error::Revoke { code, .. }) if code == revoke_error_code::MERCHANT_API_UNAVAILABLE => {
        retry_later()
    }
    Err(other) => return Err(other.into()),
}
```

Both routes are pinned by known-answer vectors in `tests/vectors.rs` next to the session ones,
shared byte-for-byte with the gateway: the charge vector signs
`POST /merchant-api/payment-methods/pm_0123456789abcdef0123456789abcdef/charges` with key
`00000000-0000-4000-8000-000000000003` and body
`{"amount":2500,"currency":"EUR","orderReference":"order-1043"}`, the revoke vector signs the
`DELETE` with nothing else.

### Save a card without a payment

Set `verify_only(true)` on the session to save a card with no payment. Send an amount of 0: the
platform sets the amount of the check. Any other amount fails with `Error::Validation` before
anything is sent. The session always saves the card, so you do not need `save_card`. It works
only with the widget. The API refuses it with `save_card(false)`, with `Integration::Fields`
and with an `agreement_id`.

```rust
use dominaite::{CheckoutSessionRequest, IdempotencyKey};

let request = CheckoutSessionRequest::new(
    0,
    "EUR",
    "card-check-8817",
    IdempotencyKey::new("card-check-8817")?,
)
.verify_only(true);
let session = client.create_checkout_session(&request)?;
```

The checkout places a small authorization to check the card. The platform releases it within
about 15 minutes, and nobody is charged. On the status read, `verify_only` is true. Its
`status` is `requires_capture`, then `cancelled` when the authorization is released. A
`stored_payment_method` that is not `None` tells you that the card is verified.

A verify-only session sends `verification.succeeded` or `verification.failed`, never a
`payment.*` event. On `verification.failed`, `decline_class` tells you why. It can be `None`,
for example when nobody declined the card. In `list_transactions` the session is a row of type
`verification`, and it is not revenue.

Verify-only sessions work only on an account where they are switched on. We switch it on for
your account. Until then, the call fails with `Error::Forbidden`, code `VERIFY_ONLY_NOT_ENABLED`
(HTTP 403). Nothing was created, and you can use the same idempotency key again.

## Subscriptions

A plan is a recurring price that you sell. An agreement subscribes one of your customers to a
plan. With scheduled charges on, the platform charges the stored card each period.

1. Create a plan once for each price with `create_plan`.
2. Create an agreement for the customer with `create_agreement`. It starts `pending` and
   charges nothing.
3. Create a subscription session: `create_checkout_session` with the `agreement_id` and the
   customer's `consent`. The checkout takes the first payment and saves the card.
4. When that payment is approved, the agreement goes `active`. With scheduled charges on, the
   platform charges each period. It sends a `charge.*` webhook for each of those charges.

Subscription sessions and scheduled charges are two separate switches: ask us (Dominaite
support) for each. Until we switch subscription sessions on, `create_checkout_session` with an
`agreement_id` fails with `Error::Refusal`, code `SUBSCRIPTIONS_NOT_ENABLED`. You can create
plans and agreements, but the agreement stays `pending`. Until we switch scheduled charges on,
the platform runs no scheduled charge and no retry.

```rust
use dominaite::{
    interval_unit, AgreementRequest, CheckoutSessionRequest, Consent, IdempotencyKey, PlanRequest,
};

let plan = client.create_plan(&PlanRequest::new(
    "Pro monthly",
    1999, // minor units, each period
    "EUR",
    interval_unit::MONTH, // day, week, month or year
    IdempotencyKey::new("plan-pro-monthly-1999-EUR")?,
))?;

let agreement = client.create_agreement(&AgreementRequest::new(
    &plan.id,
    customer_id, // your own id for the customer
    IdempotencyKey::new(format!("subscription-{subscription_id}"))?,
))?;

let session = client.create_checkout_session(
    &CheckoutSessionRequest::new(
        agreement.amount, // the agreement's amount, exactly
        &agreement.currency,
        format!("subscription-{subscription_id}"),
        IdempotencyKey::new(format!("subscription-{subscription_id}-first"))?,
    )
    .agreement_id(&agreement.id)
    // The version of the platform consent text that your page showed.
    .consent(Consent::new("recurring-2026-09", accepted_at, customer_ip)),
)?;
```

On the subscription session, the consent `text_version` is the version of the platform consent
text that your page showed: one of `recurring.consentTextVersions` in the integration contract.
On `create_agreement`, the consent `text_version` is your own label for your own wording.
Without a trial, the session amount is the agreement's amount. With a trial, you choose the
session amount. With scheduled charges on, the first scheduled charge comes when the trial ends.
When the session cannot start the subscription, it fails with `Error::Refusal`, for example with
code `SUBSCRIPTIONS_NOT_ENABLED` or `AGREEMENT_NOT_PENDING`.

The amount, the currency and the interval of a plan never change. For a new price, create a new
plan and archive the old one with `delete_plan`. The existing agreements keep their own price.
`update_plan` changes only the name, the trial and the cancel page (`PlanUpdate`). It sends no
`Idempotency-Key`, because the API does not replay a plan update.

`create_plan` and `create_agreement` need an idempotency key. The same key with the same body
answers the same object again, so you can repeat a create that timed out. The same key with
another body fails with `Error::Api`, code `IDEMPOTENCY_KEY_REUSED` (422).

`get_agreement` answers the `status` (the `agreement_status` constants) and `next_charge_at`. On
`past_due` it also answers `past_due_reason` (the `past_due_reason` constants) and `past_due_at`.
For `card_expired` and `card_revoked`, ask the customer for a new card. The status read of a
subscription session carries `is_recurring`, `agreement` (`id`, `status`, `next_charge_at`) and
`sequence`.

`cancel_agreement` stops all further charges. It does not reverse a charge that was already
placed. Cancelling a cancelled agreement succeeds again. A completed or failed agreement fails
with `Error::Api`, code `AGREEMENT_ENDED` (409).

The plan and agreement methods fail with `Error::Api` and the API's code, for example
`PLAN_NOT_FOUND` (404), `PLAN_NOT_ACTIVE` (409) or `AGREEMENT_CONSENT_REQUIRED` (422). The whole
answer is in its `raw`.

## Refunds

`create_refund` returns money on a payment, in full or in part. It takes the payment's
`transaction_id` (what the session or the charge returned) and a `RefundRequest` whose
idempotency key is required and signed exactly like a charge. Derive the key from YOUR refund
(the return or credit-note id), never per attempt: the same key answers the same refund and
never refunds twice, so after a timeout or a 500 you resend it as is.

A payments key refunds online (card-not-present) payments. A terminal key refunds a sale you
started with `create_terminal_payment`: pass the `transaction.id` of the terminal payment as
`transaction_id`. Each key gets 404 `PAYMENT_NOT_FOUND` for a payment of the other kind: a
payments key for a terminal sale, a terminal key for an online payment. Until
`get_terminal_payment` shows `transaction`, the refund of a terminal sale answers the same 404. A
key bound to one location refunds only the sales of its location. Whoever holds a key can refund
up to the paid amount of the payments that key sees, so keep the key on your server.

```rust
use dominaite::{refund_error_code, refund_status, to_minor_units, Error, IdempotencyKey, RefundRequest};

// A partial refund of 1,500 HUF. HUF has no minor unit at the gateway, so 1500 is 1500.
let request = RefundRequest::new(IdempotencyKey::new("return-7731")?)
    .amount(to_minor_units("1500", "HUF")?)
    .reason("Returned one item");

match client.create_refund(&transaction_id, &request) {
    Ok(refund) => store_refund(&order_id, &refund.refund_id), // re_..., status pending
    Err(error) if error.code() == Some(refund_error_code::REFUND_AMOUNT_EXCEEDED) => {
        // Nothing was queued and the key is not burnt. The message names what is left.
        show_error(&error.to_string())
    }
    Err(error) => return Err(error.into()),
}

// Everything still refundable: leave the amount out. The body then has no amount key at all.
let full = RefundRequest::new(IdempotencyKey::new("credit-note-2291")?);
```

The answer is HTTP 202: the refund is queued, not done. Its `status` is `pending` (queued),
`processing` (with the payment provider), `succeeded` or `failed`; the last two are final.
Read it back with `get_refund(transaction_id, refund_id)`, a signed GET with an empty key and
an empty body, or wait for the `payment.refunded` webhook, which fires once the money has moved
(its `data.transactionId` is the refund's own transaction, `data.amount` that refund's amount,
and `data.originalTransactionId` the payment you refunded). A failed refund sends NO webhook,
so poll `get_refund` if you need to know about failures.

```rust
let refund = client.get_refund(&transaction_id, &refund_id)?;
if refund.is_succeeded() {
    mark_refunded(&order_id, refund.amount);
} else if let Some(code) = refund.failure() {
    // REFUND_FAILED, REFUND_AMOUNT_EXCEEDED or PAYMENT_NOT_REFUNDABLE. Final for this key:
    // a new attempt needs a new key.
    report_failed_refund(&order_id, code);
}
```

`Refund` carries `refund_id` (`re_` plus 32 hex), `transaction_id`, `status`, `amount`,
`currency`, `failure_code`, `failure_message` and `completed_at`. The optional ones are `None`
when the gateway leaves them out. `amount` is the amount requested while `pending`
(`None` for a full refund), the amount being refunded while `processing` (`None` until a full
refund has been sized), the amount actually refunded once it has succeeded, and always `None` on
`failed`. `failure()` reads `failure_code` on a failed refund and treats an unknown code as
`REFUND_FAILED`.

The refund routes answer these codes as `Error::Api` with the status and code set, all in
`dominaite::refund_error_code`:

| Code | Status | Meaning |
|---|---|---|
| `PAYMENT_NOT_FOUND` | 404 | No payment of the kind your key refunds with this id under your account: a payments key sees online payments only, a terminal key sees terminal sales only (and only once the terminal payment shows `transaction`). |
| `REFUND_NOT_FOUND` | 404 | `get_refund` only: not picked up yet right after a 202. Read again for up to 60 seconds. |
| `PAYMENT_NOT_REFUNDABLE` | 422 | Not paid, already fully refunded, or the rest is already being refunded. Nothing queued, key not burnt. |
| `REFUND_AMOUNT_EXCEEDED` | 422 | More than what is left to refund. Nothing queued, key not burnt. |
| `IDEMPOTENCY_KEY_REUSED` | 422 | The key was first used for a different amount, reason or payment. Use a fresh key. |
| `DUPLICATE_REQUEST` | 409 | A request with this key is still running. Retry with the SAME key for up to 120 seconds. |
| `IDEMPOTENCY_KEY_REQUIRED` | 400 | The key is missing or too long. |

`refund_error_code::retry_window_seconds(code)` answers 120 for `DUPLICATE_REQUEST`, 60 for
`REFUND_NOT_FOUND` and `None` for the rest. A 500 means nothing was queued and arrives as
`Error::Transport`: retry with the same key. `REFUND_FAILED` is never an HTTP error, only a
`failure_code` on a refund that was accepted and then failed.

### List the refunds of a payment

`list_refunds(transaction_id)` answers the refunds that you created through the API, newest
first, in the shape `get_refund` answers. It also answers two totals of the payment:
`refunded_amount` and `refundable_amount`. The totals also count the refunds made in the
dashboard. Use `refundable_amount` to size the next refund. A payment that is not of the kind your
key refunds, or not yours, fails with `Error::Api`, code `PAYMENT_NOT_FOUND` (404).

```rust
let list = client.list_refunds(&transaction_id)?;
if list.refundable_amount > 0 {
    offer_refund(&order_id, list.refundable_amount);
}
```

## Register payments (terminal payments)

Your register can ask one of your card terminals to take a card payment. The register creates the
request, the Dominaite POS app on the terminal takes it, and the customer pays on the terminal.
These calls need a register key (a terminal key) with the `terminal-payments` scope. That key can
call only the terminal payment calls, plus `ping`, `get_integration_contract` and the three refund
methods (see [Refunds](#refunds)). A payments key gets 403 `INSUFFICIENT_SCOPE` here.

```sh
export DOMINAITE_TERMINAL_KEY_ID=dmk_...
export DOMINAITE_TERMINAL_SECRET=dms_...
export DOMINAITE_BASE_URL=https://api.staging.dominaite.com/payments
```

```rust
use dominaite::{
    terminal_payment_error_code, terminal_payment_status, Client, Error, IdempotencyKey,
    TerminalPaymentRequest, WaitForTerminalPaymentOptions,
};

let client = Client::new(
    std::env::var("DOMINAITE_TERMINAL_KEY_ID")?,
    std::env::var("DOMINAITE_TERMINAL_SECRET")?,
    std::env::var("DOMINAITE_BASE_URL")?,
)?;

// Derived from your sale and its attempt number: the order id carries the attempt, so
// receipt-1042-a1 is attempt 1 of this sale.
let key = IdempotencyKey::for_order("terminal", "receipt-1042-a1", 10100, "EUR")?;
let request = TerminalPaymentRequest::new("T0001234", 10100, "EUR", key) // 10100 = 101.00 EUR
    .reference("receipt-1042"); // optional, your own reference

match client.create_terminal_payment(&request) {
    Err(Error::Api { code: Some(code), .. })
        if code == terminal_payment_error_code::TERMINAL_BUSY =>
    {
        // Another request is on this terminal. Retry with the SAME key once it ended.
    }
    Err(error) => return Err(error.into()),
    Ok(payment) => {
        // Reads again and again (25 second long polls) until the status is final.
        let result = client
            .wait_for_terminal_payment(&payment.id, &WaitForTerminalPaymentOptions::default())?;

        match result.status.as_str() {
            terminal_payment_status::APPROVED => {
                // Paid. result.result can have the card scheme and the masked card number.
                // result.transaction is the payment record. It can arrive later than the
                // status: read the payment again with get_terminal_payment.
            }
            terminal_payment_status::DECLINED
            | terminal_payment_status::EXPIRED
            | terminal_payment_status::CANCELLED => {
                // What the terminal reported. Read result.transaction before you take another
                // payment: a payment record that shows a charge wins. A new attempt needs a
                // NEW idempotency key: the next number, receipt-1042-a2.
            }
            terminal_payment_status::UNKNOWN => {
                // The terminal may have charged the card. Do NOT charge again by any other
                // way. Read the payment again later with get_terminal_payment.
            }
            _ => {
                // The time limit passed first, or a status this SDK does not know: not final.
            }
        }
    }
}
```

The three calls:

- `create_terminal_payment(&TerminalPaymentRequest)` answers the new payment in status `pending`
  (HTTP 201). The request is `TerminalPaymentRequest::new(tid, amount, currency, key)` and
  `.reference(..)`. The `Idempotency-Key` is required and signed. Derive it from your sale and its attempt
  number, never at random per call. A retry of the same attempt (network error, 5xx) sends the
  same key. A new attempt uses the next number. Store the attempt count with the sale, so a crash
  cannot reuse or skip one. The same key with the same body answers the same payment (HTTP 200) and never
  starts a second one, so the client retries this call after a network failure or a 5xx, with
  one exception: `IDENTITY_UNAVAILABLE` (503) is the route's own answer and is never sent
  again, and a new attempt needs a new key. A new key always starts a new payment. `amount` is minor units, like a checkout session.
- `get_terminal_payment(id, wait_seconds)` reads one payment. `wait_seconds` is `None`, or a whole
  number from 0 to 25: the answer is held until the status is final, or until the wait ends. A
  call with `wait_seconds` is not cut by `.timeout(..)`: it waits at least `wait_seconds` plus 10
  seconds. Only a read carries `transaction`, the linked payment record (`transaction.id` is the
  `data.transaction_id` of the `payment.*` webhooks).
- `wait_for_terminal_payment(id, &WaitForTerminalPaymentOptions)` reads with the 25 second long
  poll until the status is final. The default `give_up_after` is 400 seconds: the terminal app
  has 90 seconds to take the request and 300 seconds for the result. The limit is checked between
  reads, so one read can run past it: a long poll holds up to 25 seconds, and the client's
  retries on a network error or a 5xx add more. If the limit passes first, it returns the last
  payment it read, and that status is not final: check `is_final()`. A read that returns at once
  without a final status is followed by a pause of up to one second (through the
  `.retry_sleep(..)` hook when you set one). An error returned here does not mean the payment
  failed: read the payment again, and never start a second one for the sale.

`status` is an open string. It is one of `terminal_payment_status::ALL`: `pending`, `claimed`, or
one of `terminal_payment_status::FINAL`: `approved`, `declined`, `unknown`, `cancelled`,
`expired`. A final status is a result, not an error, and the wait helper never fails for one. A
value this SDK does not know comes back as sent, and `is_final()` counts it as not final. These
statuses are separate from the checkout statuses. Do not use the `status` constants,
`CheckoutStatus::is_paid` or `is_terminal` for a terminal payment (`cancelled` is a status in
both lists, with another meaning): use `TerminalPayment::is_final` or
`terminal_payment_status::FINAL`.

**`unknown` ends the wait, not the question about the money.** The terminal may have charged the
card and we do not know yet. Do not charge the customer again by any other way (another request,
another terminal, cash) until you know. Read the payment again later: it can still move to
`approved` or `declined`. `declined`, `expired` and `cancelled` say what the terminal reported
(no charge, or no app took the request). They do not prove the card was not charged: if
`transaction` shows a charge, the payment record wins. `transaction.status` is the payment
record's status (`pending`, `processing`, `succeeded`, `failed`, `refunded`, ...), not a terminal
payment status: a paid sale reads `succeeded`, never `approved`.

The routes answer these codes as `Error::Api` with the status and code set, all in
`dominaite::terminal_payment_error_code`:

| Code | Status | What to do |
|---|---|---|
| `TERMINAL_BUSY` | 409 | Another request on this terminal is pending or claimed. Read your own earlier attempt, or retry with the **same** key once it ended, for at most 390 seconds. The client never retries it. |
| `TERMINAL_NOT_FOUND` | 404 | No terminal of yours with this TID, or at another location than your key. |
| `TERMINAL_NOT_IN_POS_MODE` | 409 | The terminal does not take payments from the Dominaite POS app (it runs in its own cash register mode). |
| `TERMINAL_PAYMENT_CURRENCY_MISMATCH` | 422 | The currency is not the one the terminal takes, or its currency is not known yet. |
| `TERMINAL_PAYMENT_NO_DEVICE`, `TERMINAL_PAYMENT_MULTIPLE_DEVICES` | 409 | The app cannot take the request. It was created and cancelled. Fix the cause, then use a **new** key. |
| `TERMINAL_PAYMENT_DEVICE_OFFLINE` | 409 | The app showed no sign of life for 2 minutes (off, asleep or no network). The request was cancelled. If the terminal was only asleep, wake it and retry at once with a **new** key. Otherwise check first that it is on with the app open. |
| `IDENTITY_UNAVAILABLE` | 503 | The terminal could not be reached on our side. The request was cancelled. Try again with a **new** key. The client does not retry it. |
| `TERMINAL_PAYMENT_NOT_FOUND` | 404 | Read only: no payment with this id under your account, or a request at another location than your key's. |
| `INVALID_CURRENCY` | 400 | The currency is not an ISO 4217 code we know. |
| `IDEMPOTENCY_KEY_REQUIRED`, `IDEMPOTENCY_KEY_REUSED` | 400, 422 | The key was missing or too long, or it was first used for another TID, amount, currency or reference. |

A cancelled payment carries `cancel_reason`, the code the create answered (`None` otherwise).
After `TERMINAL_PAYMENT_DEVICE_OFFLINE` or `IDENTITY_UNAVAILABLE`, start again with a new
Idempotency-Key (`terminal_payment_error_code::retry_with_new_key(code)` is true for both). After
`TERMINAL_PAYMENT_NO_DEVICE` or `TERMINAL_PAYMENT_MULTIPLE_DEVICES`, fix the terminal app first.

`terminal_payment_error_code::retry_window_seconds(code)` answers 390 for `TERMINAL_BUSY`, 300 for
`SERVICE_UNAVAILABLE` and `None` for the rest. Three codes arrive as other errors.
`Error::Forbidden` carries the 403 codes `TERMINAL_PAYMENTS_NOT_ENABLED` (an Owner or Admin
switches terminal payments on in the location's settings) and `INSUFFICIENT_SCOPE`. A 503
`SERVICE_UNAVAILABLE` is an `Error::Transport` that the client retries with the same key. While
terminal payments are off for the platform, the create answers an `Error::Api` 404 with no code.

## Webhooks

Webhooks are how you find out a payment succeeded without asking. Point an endpoint at your
server on the dashboard's **Webhooks** tab, pick the events you care about, and store the
`whsec_...` secret it shows you - it is shown exactly once, and regenerating it kills the old
one. You can also register endpoints from your code: see
[Manage endpoints with the API](#manage-endpoints-with-the-api).

**Verify the signature before you parse the body.** An unverified webhook is an
unauthenticated stranger POSTing JSON at your server.

```rust
use dominaite::{verify_webhook, WebhookError, WebhookEvent, DEFAULT_TOLERANCE_SECS};

// `body` must be the RAW request body, byte for byte as received.
match verify_webhook(body, signature_header, &secret, DEFAULT_TOLERANCE_SECS, None) {
    Ok(()) => {
        let event = WebhookEvent::parse(body)?;
        // Dedupe on event.id, enqueue the work, then answer 2xx.
    }
    Err(WebhookError::TimestampOutOfTolerance { .. }) => { /* replay, or your clock drifted */ }
    Err(_) => { /* wrong secret, or the body was modified in flight */ }
}
```

The arguments are `(payload, signature_header, secret, tolerance_secs, now)`. `now` is
`Option<u64>` unix seconds for tests and pinned vectors; pass `None` in a real handler to read
the system clock. The MAC comparison is constant-time, and it runs before the timestamp check
so an unsigned request learns nothing about your tolerance window.

The signature arrives in `X-Webhook-Signature` as `t={digits},v1={64 lowercase hex}`: an
HMAC-SHA256 over `"{t}.{raw_body}"` keyed with the UTF-8 bytes of your `whsec_` secret. The
default tolerance is 300 seconds, which matches the server.

The header grammar is closed, and anything outside it is a `MalformedSignature`: no
whitespace anywhere, exactly one `t` and one `v1` (a repeat rejects the header even when one
candidate carries a valid MAC), an element without `=` rejects, `t` is one or more raw ASCII
digits fed verbatim into the signed string, and `v1` is exactly 64 lowercase hex characters.
Unknown keys are ignored so a future `v2` can roll out alongside `v1`.

Getting the raw body is the part frameworks get wrong. If your handler hands you a parsed
struct and you re-serialize it to verify, key order or whitespace will differ and every
delivery will fail as `SignatureMismatch`. Read the bytes before any JSON layer touches them.

### The envelope

Flat JSON, no `success` wrapper - do not branch on a `success` field, there isn't one.

```json
{
  "id": "<delivery id - your dedupe key>",
  "type": "payment.succeeded",
  "apiVersion": "2026-09-25",
  "createdAt": "<ISO 8601 UTC instant of the transition>",
  "data": {
    "transactionId": "...",
    "orderReference": "order-123",
    "orderId": "dom_0f1e2d3c4b5a69788796a5b4c3d2e1f0",
    "pspReference": "...",
    "description": "Pro plan",
    "status": "succeeded",
    "previousStatus": "pending",
    "kind": "sale",
    "amount": 8440,
    "grossAmount": 8701,
    "surchargeAmount": 261,
    "currency": "EUR",
    "paymentMethod": "card",
    "walletType": null,
    "paymentMethodBrand": "visa",
    "paymentMethodLast4": "4242",
    "originalTransactionId": null,
    "idempotencyKey": "order-123"
  }
}
```

Amounts are minor units. On `payment.*` events `amount` is what you are PAID (base), while
`grossAmount` is the card movement; on `payment.refunded` the `amount` is what went back to the
customer. `surchargeAmount`, `previousStatus`, `kind` and `originalTransactionId` are nullable.

Every `payment.*` event carries the same identification fields. `orderReference` is your own
order reference, the field to match deliveries to orders on; it is null for payments not
started through the API, and refund and cancel events carry the original payment's.
`orderId` is the hosted checkout order id, null on refunds, cancellations and payments outside
hosted checkout. `pspReference` is the payment processor's reference, null until the processor
reports it (read `get_status` later to pick it up); refund and cancel events carry the original
sale's. `description` is what you sent on create session, null on refunds and cancellations.
`paymentMethodBrand` and `paymentMethodLast4` are filled once a card payment was attempted and
null otherwise. `idempotencyKey` is null on refund and dispute events.

`apiVersion` is the dated version of the payload shape the event was rendered in, currently
`2026-09-25`. Fields are only ever added under a version, never renamed or removed, so ignore
fields you do not recognise. A redelivery keeps the `apiVersion` of its first attempt.
`WebhookEvent::api_version` is `None` on deliveries from servers that predate the field.

`WebhookEvent` gives you `id`, `event_type` (`type` on the wire), `api_version`, `created_at` and
`data` as a `serde_json::Value`, whose shape depends on the type.

`event.payment_data()` types `data` on `payment.*` and `verification.*` events as
`PaymentEventData` (`transaction_id`, `status`, `previous_status`, `kind`, `amount`,
`gross_amount`, `surcharge_amount`, `currency`, `payment_method`, `wallet_type`,
`original_transaction_id`, `idempotency_key`, `order_reference`, `order_id`, `psp_reference`,
`description`, `payment_method_brand`, `payment_method_last4`, `stored_payment_method`,
`verify_only`, `decline_class`, `terminal_payment`) and is `None` on other event types.
`verify_only` is true only on a `verification.*` event. Webhooks
spell unset values as explicit `null`; they read as `None`, the same as a missing field.

On a payment taken on a terminal that you started with `create_terminal_payment`,
`payment.succeeded` and `payment.failed` carry `terminal_payment` (`id`, `terminal_reference` and
`reference`; each is `None` when the delivery sent none or a null). It is `None` on every other event, so check it before
you read it.

`event.charge_data()` types `data` on `charge.*` events as `ChargeEventData` (`charge_id`, then
`transaction_id`, `stored_payment_method_id`, `agreement_id`, `customer_reference`, `outcome`,
`period_number`, `attempt_number`, `amount`, `currency`, `payment_method` with `brand` and
`last4`, `order_reference`, `description`, `decline_class`, `decline_code`, `next_attempt_at`,
`next_charge_at`, `sequence`). `outcome` is one of the `charge_outcome` constants.
`event.agreement_data()` types `data` on `agreement.*` events as `AgreementEventData` (`id`,
then `plan_id`, `customer_reference`, `stored_payment_method_id`, `status`, `previous_status`,
`amount`, `currency`, `interval_unit`, `interval_count`, `period_count`, `trial_days`,
`next_charge_at`, `activated_at`, `cancelled_at`, `version`, `sequence`). Every field but the id
is an `Option`. Both return `None` on other event types.

A typed view never fails the delivery. When one field has an unexpected type, for example
`"paymentMethod":"visa"` where an object belongs, `payment_data()`, `charge_data()` or
`agreement_data()` returns `None` for the whole object, not for that one field. The signature
still verifies, and `event.data` keeps every field as sent, so read what you need from it.

`payment.succeeded` (and `payment.requires_capture` for an authorization) can carry
`data.storedPaymentMethod`, the card the payment kept on file. `stored_payment_method` (also
`event.stored_payment_method()`) is the same `StoredPaymentMethod` that `get_status` returns
(id, brand, last4, expiry, `status` of `active`, `revoked`, `expired` or `retired`, and
`retired_reason`).

```json
"storedPaymentMethod": { "id": "pm_0123456789abcdef0123456789abcdef", "brand": "visa", "last4": "4242", "expiryMonth": 12, "expiryYear": 2030, "status": "active" }
```

It is `None` (null on the wire) when no card was saved and on every other event. It can also be
`None` when a card WAS saved, because the card can be stored after the approval was announced:
a server-to-server sale that succeeded synchronously and a sale settled by a later sweep are
the known cases. The status read is the source of truth, so on a `save_card` session whose
event has no `storedPaymentMethod`, call `get_status` to pick the card up. `charge.*` events
name their card by `data.storedPaymentMethodId` instead.

### Ordering

`agreement.*` and `charge.*` events carry `data.sequence`, an integer that counts the announced
changes of one object; `WebhookEvent::sequence()` reads it (`None` on `payment.*` events and on
servers that predate it).

> Deliveries can arrive out of order. Keep the highest sequence you have processed per object
> and discard any event whose sequence is not higher; when you need current state, read the
> object by id. createdAt can repeat across events, so order by sequence, not createdAt. A
> sequence of 0 only comes from events recorded before the counter existed; treat it as older
> than any positive number.

The object is:

- `agreement.*`: the agreement, `data.id`.
- `charge.*` the platform placed for an agreement: the agreement period, `data.agreementId` plus
  `data.periodNumber`, so the `charge.retrying` and `charge.failed` events of one period compare
  across attempts.
- `charge.*` for a one-off charge you initiated: `data.chargeId`.

A redelivery of an event carries the same sequence. `PaymentMethodCharge::sequence` is the
charge's current sequence as the charge route returns it (`Option<i64>`, `None` until the server
sends it).

### Events

The `dominaite::event_type` constants name every event type, in three groups:

- `event_type::PAYMENT`: `payment.succeeded`, `payment.failed`, `payment.requires_capture`,
  `payment.cancelled`, `payment.abandoned`, `payment.refunded`, `payment.disputed`.
- `event_type::RECURRING`: `agreement.activated`, `agreement.past_due`, `agreement.cancelled`,
  `charge.succeeded`, `charge.failed`, `charge.retrying`.
- `event_type::VERIFICATION`: `verification.succeeded`, `verification.failed`.

An endpoint can subscribe to any of them, exact case. Registering anything else is rejected.
Ignore an event type that you do not know: a later release can add one.

`payment.succeeded` is the only signal that means money is in hand. `requires_capture` includes
approved pre-auth holds, `cancelled` is a pre-completion void only, `abandoned` is the sweep's
verdict on a checkout that was never paid, and `refunded` fires once per refund from the refund
ledger row rather than from the parent flipping status. `pending` and `processing` are not
webhooked at all - poll session status if you want in-flight UX.

### Delivery

Delivery is **at-least-once**, so the same event can arrive twice and you must dedupe on `id`.
Respond 2xx quickly and queue the work; doing it inline is how you end up timing out and
collecting retries you did not want.

Failed deliveries are retried up to your endpoint's `RetryCount` (default 3, max 10, 0 disables)
spaced 1m / 5m / 30m / 2h / 12h. An endpoint whose initial attempt and every configured retry
fail consecutively is auto-disabled; a later successful delivery re-enables it. Disabling an
endpoint yourself in the dashboard is never overridden. You get at most 25 active endpoints.

### Reconciliation is still mandatory

Webhooks complement your reconciliation sweep, they do not replace it. There are real loss
windows - there is no publish outbox, and chains parked on a disabled endpoint stay parked - so
keep a periodic sweep that reads status for orders you believe are unpaid and settles the
difference. Treat webhooks as the fast path and the sweep as the source of truth.

### Manage endpoints with the API

These three methods need a reporting key with the `webhooks:manage` scope (see
[Key scopes](#key-scopes)).

```rust
use dominaite::{event_type, IdempotencyKey, WebhookEndpointRequest};

let endpoint = client.create_webhook_endpoint(&WebhookEndpointRequest::new(
    "https://shop.example/webhooks/dominaite",
    event_type::PAYMENT.iter().chain(&event_type::RECURRING).copied(),
    IdempotencyKey::new("webhook-shop-2026-10")?,
))?;
// Only this answer carries the secret. Store it now.
store_secret(&endpoint.id, endpoint.secret.as_deref());

for endpoint in client.list_webhook_endpoints()? {
    println!("{} {} {}", endpoint.id, endpoint.status, endpoint.url);
}

client.delete_webhook_endpoint(&old_endpoint_id)?;
```

`create_webhook_endpoint` needs an idempotency key. Only its first answer carries the signing
secret (`whsec_` followed by 64 hex characters). A replay with the same key answers the same
endpoint without the secret. Lost the secret? Delete the endpoint and create it again. The `Debug`
output of `WebhookEndpoint` never shows the secret.

After a timeout or a 503, send the create again with the SAME key; the client does not do it for
you. If the answer has no secret, delete that endpoint and create it again with a new key. Never
answer a timeout with a new key: that can register a second endpoint. The url must be HTTPS on a
public host, or the create fails with `Error::Api`, code `WEBHOOK_URL_REJECTED` (400). With 25
active endpoints, it fails with `WEBHOOK_LIMIT_REACHED` (409).

A key used again more than a day after its first use, while its endpoint still exists, fails
with `WEBHOOK_ALREADY_REGISTERED` (409). The id of that endpoint is in the error's `raw`, under
`error.params.webhookId`. Use a fresh key for a new endpoint.

`list_webhook_endpoints` answers your endpoints, newest first: every active endpoint and your
newest 1000 inactive ones. It never shows a secret. `delete_webhook_endpoint` removes an
endpoint, and it stops receiving deliveries. An id that is unknown or already deleted fails
with `WEBHOOK_NOT_FOUND` (404). After a lost answer, a retry therefore fails with 404: treat
that as done.

## Status polling (fallback)

Use this when you cannot receive webhooks - local development with no public URL, or a network
that will not accept inbound requests - and as the read side of the reconciliation sweep above.

```rust
let status = client.get_status(&session.transaction_id)?;
if status.is_paid() { /* fulfil the order */ }
```

`status.status` is one of `pending`, `processing`, `succeeded`, `failed`, `refunded`,
`partially_refunded`, `cancelled`, `disputed`, `requires_capture`, `abandoned` (the
`dominaite::status` constants). **`succeeded` is the only value that means the customer paid** -
that is what `is_paid()` answers. `is_terminal()` tells you whether to stop polling, and reports
a status it does not recognise as NOT terminal, so a value the API adds later makes you keep
polling instead of closing an open order. Keep polling on `pending`, `processing`,
`requires_capture` and `disputed` - none of them is terminal (a dispute can still go either
way).

`requires_capture` is **not** "unpaid": the payer has already paid and the funds are held
awaiting capture, which is why `is_paid()` (settled) and `is_terminal()` (finished) both answer
false for it. Never treat it as an abandoned order.

`status.payment_method` says how the payer paid (`card`, `wallet`, `bank_transfer` or `sepa`,
the `dominaite::payment_method` constants) and `status.wallet_type` which wallet (`apple_pay`,
`google_pay`, `samsung_pay`, the `dominaite::wallet_type` constants). Both are `None` while the
payment is open and on older transactions, and `wallet_type` is `None` for non-wallet payments.
They are reporting data, not a money-flow switch: a wallet payment refunds, captures and
disputes like a card, so do not branch payment handling on them. A `wallet_type` outside the
constants is a wallet added after this release, still valid.

Call this from your server, never from the browser, and poll after the payer returns to you or
on your order timeout - not in a tight loop. The platform allows 60 requests per minute per API
key and 120 per minute per IP; over that you get `Error::RateLimited`.

Every response type also carries `raw` (a `serde_json::Value`) with the unparsed payload, for
fields the structs do not model yet.

## Transactions

`list_transactions` lists your payments created in a window, oldest first. It needs a reporting
key with the `transactions:read` scope (see [Key scopes](#key-scopes)). The rows are checkout
payments, charges on saved cards and verify-only sessions. A refund is not a row of its own: it
shows on its payment, in `refunded_amount` and `status`.

```rust
use dominaite::{transaction_type, TransactionListParams};

let mut params =
    TransactionListParams::new("2026-10-01T00:00:00Z", "2026-10-08T00:00:00Z").limit(100);
loop {
    let page = client.list_transactions(&params)?;
    for transaction in &page.items {
        if transaction.transaction_type != transaction_type::VERIFICATION {
            book(transaction);
        }
    }
    match page.next_cursor {
        Some(cursor) => params = params.cursor(cursor),
        None => break,
    }
}
```

1. The window is `from` (inclusive) to `to` (exclusive), on the creation time of the payment.
   Both are ISO 8601 UTC, at most 31 days apart.
2. Send `next_cursor` back as the cursor, with the same `from`, `to`, settlement window and
   `status`, until it is `None`. Paging never repeats or skips a row.
3. A page holds 1 to 100 rows (`limit`, 50 by default).
4. `status` lists only the payments that are in that status now.

`fee`, `net_amount`, `settled_at` and `payout_id` are `None` until the acquirer settles the
payment. This is usually the next business day. `net_amount` is `amount` minus the fee of this
payment only. Deductions on the whole payout are not in it. To get one settlement day, call
`.settled("2026-10-13", "2026-10-14")` with that day and the next day, and a `from` and `to`
that cover when those payments were created, for example the last 31 days.

Each row has the status at the time of the read. For a statement, end the window a few minutes
in the past, so payments still being written are not missed. Read again later to pick up
changes such as refunds. The parameters travel in the query string, which is not part of the
signature.

## Integration contract

`get_integration_contract` reads the machine-readable contract of the API: its routes, fields,
vocabularies and error codes. Every key can read it. `IntegrationContract` types `version`,
`statuses` and `webhook_event_catalog` (the `payment.*` event types). `raw` keeps the whole
document, for example `recurring.consentTextVersions` and
`recurring.subscriptionSessionOutcomes`. Check `version` in a startup or CI check to learn when
the API moved on.

```rust
let contract = client.get_integration_contract()?;
let consent_versions = &contract.raw["recurring"]["consentTextVersions"];
```

## Errors

Every call returns `Result<T, dominaite::Error>`. `Error` is an enum implementing
`std::error::Error`; match on the variant, and read `error.code()` for the machine-readable
string where there is one.

Every error the API answered carries a request id: `error.request_id()`. Every result type
carries it too, in its `request_id` field. It is the `Dominaite-Request-Id` response header,
else `metadata.requestId` in the body. Give it to Dominaite support to find the call. It is
`None` on `Error::Validation`, which never reached the network, when no answer came back, and
on the calls that return `()` (the DELETE routes).

| Variant | When | What to do |
|---|---|---|
| `Error::Refusal { code, .. }` | HTTP 200 with `success: false`. | Branch on `code`. Do not blind-retry. |
| `Error::Auth { code, .. }` | 401. `code` is `INVALID_API_KEY`, `INVALID_SIGNATURE`, `TIMESTAMP_OUT_OF_RANGE`, or `IP_NOT_ALLOWED`. | Fix the key id, secret, server clock, or allowlist. Never retry-loop. |
| `Error::Forbidden { code, .. }` | 403. The request was signed correctly, but this key may not do this. `INSUFFICIENT_SCOPE`: the key does not hold the scope the route needs. `VERIFY_ONLY_NOT_ENABLED`: verify-only is not on for your account. `TERMINAL_PAYMENTS_NOT_ENABLED`: terminal payments are not on for the terminal's location. | `INSUFFICIENT_SCOPE`: use a key that holds the scope; a key's scopes are fixed when it is issued. `VERIFY_ONLY_NOT_ENABLED`: we switch it on for your account. `TERMINAL_PAYMENTS_NOT_ENABLED`: an Owner or Admin of your account switches terminal payments on in the location's settings. Never retry-loop. |
| `Error::Transport { .. }` | Network failure, timeout, or a 5xx (outside the charge and revoke answers below), including one whose body is an HTML error page from a proxy. `code()` keeps the gateway code when it sent one, e.g. `MERCHANT_API_UNAVAILABLE`, and `http_status()` the status. The cause is reachable through `source()`. | The client already retried it on a call that is safe to replay. Retry later with the **same** idempotency key. `error.is_retryable()` is true only here. |
| `Error::RateLimited { retry_after_seconds, code, .. }` | 429. The platform allows 60 requests per minute per API key and 120 per minute per IP (`code` `RATE_LIMIT_EXCEEDED`). The charge route has two limits of its own: `CHARGE_VELOCITY_EXCEEDED` and `CHARGE_DECLINE_RATE_EXCEEDED` (constants in `dominaite::rate_limit_error_code`). | Wait `retry_after_seconds` (or back off yourself when it is `None`), then send the request again with the **same** idempotency key. Never auto-retried: `is_retryable()` is false. |
| `Error::Charge { status, code, charge, transaction_id, .. }` | `charge_payment_method` got an error code instead of a charge: a 4xx other than 400, 401, 403 and 429 (for example 404 `PAYMENT_METHOD_NOT_FOUND`, 409, 422), a 502 or a 503. | Branch on `code` (see [Stored payment methods](#stored-payment-methods-recurring)). `CHARGE_OUTCOME_UNKNOWN` carries the `transaction_id` to poll; never retry it under a new key. |
| `Error::Revoke { status, code, .. }` | `revoke_payment_method` was refused: 502 `UPSTREAM_CONTRACT_ERROR` or 503 `MERCHANT_API_UNAVAILABLE`. Nothing changed. | Retry later on 503; contact support on 502. |
| `Error::Api { status, code, .. }` | Any other rejecting or unexpected response. `code` carries the API's machine-readable reason when it sent one, e.g. `IDEMPOTENCY_KEY_REQUIRED` on a 400, `STOREFRONT_NOT_WHITELISTED` on a 409, `UNSUPPORTED_API_VERSION` on a 400 (`dominaite::versioning_error_code`; the crate does not send a `Dominaite-Version` header), every refund code (see [Refunds](#refunds)) and every terminal payment code (see [Register payments](#register-payments-terminal-payments)). | Inspect `status` and `code`. `raw` keeps the whole envelope, with `error.validationErrors` and `error.params`. A 404 from `get_status` is an unknown transaction id. |
| `Error::Validation { .. }` | Bad arguments (non-positive amount, missing field, malformed key id). | Fix the call; nothing was sent. |

Refusal codes on `Error::Refusal`:

- `PAYMENT_PROCESSING_UNAVAILABLE` - card payments are off right now; retry later.
- `DUPLICATE_REQUEST` - a session for this idempotency key is open but cannot be handed back
  right now (a concurrent create, or an expired session not yet replaced); re-POST the same key
  shortly, never a fresh one. A clean replay of an open session is not a refusal: it returns
  the original session.
- `ALREADY_PROCESSED` - this idempotency key's payment already completed.
- `PRIOR_ATTEMPT_FAILED` - the earlier attempt with this key failed; use a fresh key. The
  order-derived key is spent, so derive the next one from a new attempt id (for example
  `order-1042-2` as the `order_id`).
- `IDEMPOTENCY_KEY_REUSED` - same key sent with a different body; use a fresh key.

All five arrive as HTTP 200 with `success: false`, not as an HTTP error status.

Every refusal code is a constant in `dominaite::session_error_code` (`REFUSALS` lists them).

A subscription session (one with an `agreement_id`) has refusal codes of its own, for example
`AGREEMENT_NOT_PENDING`, `AGREEMENT_SESSION_OPEN` or `SUBSCRIPTIONS_NOT_ENABLED`. They also
arrive as `Error::Refusal`, and nothing was created. The integration contract lists them under
`recurring.subscriptionSessionOutcomes`. Their constants are in `dominaite::session_error_code`
too, and `REFUSALS` lists them after the five above.

### Storefront errors

A merchant with more than one website has a storefront (an online location) per site. When the
storefront cannot take payments, session creation fails with a real HTTP status rather than a
200 refusal, so these arrive as `Error::Api` with the code set:

| Code | Status | Meaning |
|---|---|---|
| `STOREFRONT_NOT_WHITELISTED` | 409 | The site's domain is not whitelisted with the payment provider yet. |
| `STOREFRONT_INACTIVE` | 409 | The storefront was deactivated or deleted. |
| `STOREFRONT_MISMATCH` | 400, or 200 on a replay | The API key is bound to one storefront and the request named another. A replay of the same key can answer it as an HTTP 200 refusal; it still arrives as `Error::Api`, with `status` 200. |

None of them fixes itself on a retry, and none is a code bug on your side: the fix is in the
Dominaite backoffice or onboarding. Show the customer "payments are unavailable" and alert your
team.

```rust
use dominaite::session_error_code;

match client.create_checkout_session(&request) {
    Err(error) if error.code() == Some(session_error_code::STOREFRONT_NOT_WHITELISTED) => {
        alert_ops("storefront not whitelisted yet");
    }
    other => { /* ... */ }
}
```

### Recovering from a replay refusal

When your idempotency key collides with an earlier attempt, the refusal names the transaction it
collided with, so you can reconcile instead of minting a second payment:

```rust
match client.create_checkout_session(&request) {
    Err(Error::Refusal { transaction_id: Some(id), .. }) => {
        let status = client.get_status(&id)?;
        // Now you know what the earlier attempt actually did.
    }
    other => { /* ... */ }
}
```

`transaction_id` is `None` when the API did not name one (a concurrent-race `DUPLICATE_REQUEST`
knows the key is taken but not yet by which row), so match on `Some` rather than unwrapping.

One replay is not a refusal at all. A session that expired unpaid is superseded: from a few
minutes past its expiry, calling `create_checkout_session` again with the same key returns an
ordinary `Ok` with a fresh session (new `transaction_id`, same key), so a customer who comes
back late just pays. Keep the order-derived key for the life of the order to keep that path
open. The band is not endless - once the platform has independently closed the attempt (about
an hour past expiry), the replay answers `PRIOR_ATTEMPT_FAILED` and the key is spent; reconcile
and use a fresh key.

## The three identifiers

- `transaction_id` - Dominaite's payment id. Store it, poll status with it.
- `order_reference` - your own id, echoed back. This is what you search for in your dashboard,
  so put your order or cart id there.
- `order_id` (`dom_...`) - the provider-facing correlation id. You never need it.
- `psp_reference` - the payment processor's reference for the transaction, on `get_status` and
  `payment.*` webhooks. `None` until known; refund and cancel events carry the original sale's.

## Versioning and support

The crate is 0.x on purpose, and it follows Cargo's rules for 0.x versions:

- A minor release (0.6 to 0.7) can contain breaking changes. `CHANGELOG.md` lists them under
  "Breaking", with what to change.
- A patch release (0.6.0 to 0.6.1) contains fixes and additions only.

The minimum supported Rust version is 1.85 (`rust-version` in `Cargo.toml`). CI tests every
change on 1.85 and on stable. A raise of the minimum version is a breaking change and comes in
a minor release.

The API tells you when to upgrade. When your SDK version is deprecated, API responses carry a
`Dominaite-Sdk-Notice` header with the current version and a sunset date. The client sends it
to your `.on_warning` hook once per distinct value (see
[Logging and warnings](#logging-and-warnings)). Forward that hook to your logs, so the notice
reaches someone before the sunset date. When the header is absent, nothing changes.

Report security problems privately, as [SECURITY.md](SECURITY.md) says.
