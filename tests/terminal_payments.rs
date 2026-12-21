//! Register payments (terminal payments) against the loopback mock:
//! `create_terminal_payment`, `get_terminal_payment` and
//! `wait_for_terminal_payment` on `/merchant-api/terminal-payments`. The
//! constants are pinned against `terminal-payments-contract.json`. No network,
//! no credentials.

// Only part of the mock server is needed here; the client tests use the rest.
#[allow(dead_code)]
mod support;

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::Value;

use dominaite::{
    sign_request, status, terminal_payment_error_code, terminal_payment_status, Client, Error,
    IdempotencyKey, PaymentEventData, SignRequest, TerminalPaymentRequest,
    WaitForTerminalPaymentOptions, WebhookEvent, TERMINAL_PAYMENTS_PATH,
};
use support::{MockServer, Recorded, Reply};

const KEY_ID: &str = "dmk_0123456789abcdef0123456789abcdef";
const SECRET: &str = "dms_0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
const PAYMENT_ID: &str = "3f2b8c1e-9a4d-4e6f-8b7a-1c2d3e4f5a6b";
const SALE_KEY: &str = "terminal-receipt-1042-10100-EUR";
const CONTRACT: &str = include_str!("terminal-payments-contract.json");

fn contract() -> Value {
    serde_json::from_str(CONTRACT).expect("the terminal payment fixture is valid JSON")
}

/// Every wait the client asked for, in order.
#[derive(Clone, Default)]
struct Waits(Arc<Mutex<Vec<Duration>>>);

impl Waits {
    fn all(&self) -> Vec<Duration> {
        self.0.lock().unwrap().clone()
    }
}

fn client_for(server: &MockServer) -> Client {
    Client::builder(KEY_ID, SECRET)
        .base_url(format!("{}/api", server.base_url()))
        .timeout(Duration::from_secs(5))
        // Retries stay on; the waits between them cost no time here.
        .retry_sleep(|_| {})
        .build()
        .expect("valid credentials")
}

/// A client that records the waits instead of sleeping.
fn recording_client(server: &MockServer) -> (Client, Waits) {
    let waits = Waits::default();
    let recorder = waits.clone();
    let client = Client::builder(KEY_ID, SECRET)
        .base_url(format!("{}/api", server.base_url()))
        .timeout(Duration::from_secs(5))
        .retry_sleep(move |delay| recorder.0.lock().unwrap().push(delay))
        .build()
        .expect("valid credentials");
    (client, waits)
}

fn sale_key() -> IdempotencyKey {
    IdempotencyKey::new(SALE_KEY).expect("a valid idempotency key")
}

fn request() -> TerminalPaymentRequest {
    TerminalPaymentRequest::new("T0001234", 10100, "EUR", sale_key()).reference("receipt-1042")
}

fn payment_path() -> String {
    format!("{TERMINAL_PAYMENTS_PATH}/{PAYMENT_ID}")
}

fn payment_json(status: &str, extra: &str) -> String {
    format!(
        r#"{{"id":"{PAYMENT_ID}","status":"{status}","tid":"T0001234","amount":10100,"currency":"EUR","reference":"receipt-1042","terminalReference":"TP0123456789ABCDEF","createdAt":"2026-12-02T10:00:00Z","expiresAt":"2026-12-02T10:01:30Z"{extra}}}"#
    )
}

/// The gateway envelope around a terminal payment, at the status the route
/// answers with.
fn payment_reply(http_status: u16, status: &str, extra: &str) -> Reply {
    Reply::Json(
        http_status,
        format!(
            r#"{{"success":true,"data":{},"metadata":{{"requestId":"r1"}}}}"#,
            payment_json(status, extra)
        ),
    )
}

fn assert_signature_matches(recorded: &Recorded, expected_path: &str, idempotency_key: &str) {
    let expected = sign_request(SignRequest {
        secret: SECRET,
        timestamp: recorded.header("X-Timestamp").expect("X-Timestamp sent"),
        method: &recorded.method,
        path: expected_path,
        idempotency_key,
        body: &recorded.body,
    });
    assert_eq!(
        recorded.header("X-Signature"),
        Some(expected.as_str()),
        "the signature does not cover what was sent"
    );
}

#[test]
fn create_sends_the_path_the_body_and_the_signed_idempotency_key() {
    let server = MockServer::start(vec![payment_reply(201, "pending", "")]);

    let payment = client_for(&server)
        .create_terminal_payment(&request())
        .expect("a 201 is a terminal payment");

    let recorded = server.only_request();
    assert_eq!(recorded.method, "POST");
    // The signed path is the canonical path; the request goes to the /api prefix.
    assert_eq!(recorded.path, format!("/api{TERMINAL_PAYMENTS_PATH}"));
    assert_eq!(
        recorded.body,
        r#"{"tid":"T0001234","amount":10100,"currency":"EUR","reference":"receipt-1042"}"#
    );
    assert_eq!(recorded.header("Idempotency-Key"), Some(SALE_KEY));
    assert_signature_matches(&recorded, TERMINAL_PAYMENTS_PATH, SALE_KEY);

    assert_eq!(payment.id, PAYMENT_ID);
    assert_eq!(payment.status, terminal_payment_status::PENDING);
    assert_eq!(payment.tid, "T0001234");
    assert_eq!(payment.amount, 10100);
    assert_eq!(payment.currency, "EUR");
    assert_eq!(payment.reference.as_deref(), Some("receipt-1042"));
    assert_eq!(payment.terminal_reference, "TP0123456789ABCDEF");
    assert_eq!(payment.expires_at, "2026-12-02T10:01:30Z");
    assert!(!payment.is_final());
    assert_eq!(payment.request_id.as_deref(), Some("r1"));
    // raw is the unwrapped payment object, not the envelope.
    assert_eq!(payment.raw["id"], PAYMENT_ID);
    assert!(payment.raw.get("success").is_none());
}

#[test]
fn create_without_a_reference_sends_none_and_reads_absent_fields_as_none() {
    let server = MockServer::start(vec![Reply::enveloped(&format!(
        r#"{{"id":"{PAYMENT_ID}","status":"pending","tid":"T0001234","amount":10100,"currency":"EUR","terminalReference":"TP0123456789ABCDEF","createdAt":"2026-12-02T10:00:00Z","expiresAt":"2026-12-02T10:01:30Z"}}"#
    ))]);

    let payment = client_for(&server)
        .create_terminal_payment(&TerminalPaymentRequest::new(
            "T0001234",
            10100,
            "EUR",
            sale_key(),
        ))
        .expect("a payment");

    assert_eq!(
        server.only_request().body,
        r#"{"tid":"T0001234","amount":10100,"currency":"EUR"}"#
    );
    assert_eq!(payment.reference, None);
    assert_eq!(payment.claimed_at, None);
    assert_eq!(payment.completed_at, None);
    assert_eq!(payment.result, None);
    assert_eq!(payment.transaction, None);
}

#[test]
fn create_validates_its_arguments_before_anything_is_sent() {
    let server = MockServer::start(vec![payment_reply(201, "pending", "")]);
    let client = client_for(&server);

    let bad = [
        TerminalPaymentRequest::new(" ", 10100, "EUR", sale_key()),
        TerminalPaymentRequest::new("T".repeat(51), 10100, "EUR", sale_key()),
        TerminalPaymentRequest::new("T0001234", 0, "EUR", sale_key()),
        TerminalPaymentRequest::new("T0001234", 10100, "", sale_key()),
        request().reference("r".repeat(65)),
    ];
    for request in &bad {
        let error = client
            .create_terminal_payment(request)
            .expect_err("a bad request");
        assert!(matches!(error, Error::Validation { .. }), "{error:?}");
    }
    assert!(server.requests().is_empty(), "nothing may be sent");
}

#[test]
fn a_replay_answers_200_with_the_same_payment() {
    let server = MockServer::start(vec![payment_reply(200, "claimed", "")]);

    let payment = client_for(&server)
        .create_terminal_payment(&request())
        .expect("a 200 replay is a terminal payment");

    assert_eq!(payment.id, PAYMENT_ID);
    assert_eq!(payment.status, terminal_payment_status::CLAIMED);
}

#[test]
fn get_builds_the_wait_seconds_query_and_does_not_sign_it() {
    let server = MockServer::start(vec![payment_reply(200, "claimed", "")]);

    // An upper-case id is signed in lower case, like every id in a path.
    let payment = client_for(&server)
        .get_terminal_payment(&PAYMENT_ID.to_uppercase(), Some(7))
        .expect("a read");

    let recorded = server.only_request();
    assert_eq!(recorded.method, "GET");
    assert_eq!(
        recorded.path,
        format!("/api{}?waitSeconds=7", payment_path())
    );
    // GET signs the path without the query, an empty key and an empty body.
    assert_eq!(recorded.header("Idempotency-Key"), None);
    assert_eq!(recorded.body, "");
    assert_signature_matches(&recorded, &payment_path(), "");
    assert_eq!(payment.status, terminal_payment_status::CLAIMED);
}

#[test]
fn get_without_wait_seconds_sends_no_query() {
    let server = MockServer::start(vec![payment_reply(200, "pending", "")]);

    client_for(&server)
        .get_terminal_payment(PAYMENT_ID, None)
        .expect("a read");

    assert_eq!(
        server.only_request().path,
        format!("/api{}", payment_path())
    );
}

#[test]
fn get_rejects_a_bad_id_and_a_wait_over_25_seconds_without_sending() {
    let server = MockServer::start(vec![payment_reply(200, "pending", "")]);
    let client = client_for(&server);

    for error in [
        client.get_terminal_payment("not-an-id", None).unwrap_err(),
        client
            .get_terminal_payment(PAYMENT_ID, Some(26))
            .unwrap_err(),
        client
            .wait_for_terminal_payment("../refunds", &WaitForTerminalPaymentOptions::default())
            .unwrap_err(),
    ] {
        assert!(matches!(error, Error::Validation { .. }), "{error:?}");
    }
    assert!(server.requests().is_empty(), "nothing may be sent");
}

#[test]
fn a_read_carries_the_result_and_the_linked_transaction() {
    let server = MockServer::start(vec![payment_reply(
        200,
        "approved",
        r#","claimedAt":"2026-12-02T10:00:05Z","completedAt":"2026-12-02T10:00:40Z","result":{"resultCode":"00","authorizationCode":"123456","maskedPan":"411111******1111","cardScheme":"VISA","terminalTransactionId":"tt-9","message":"APPROVED"},"transaction":{"id":"11111111-1111-4111-8111-111111111111","status":"succeeded","linkedAt":"2026-12-02T10:00:41Z"}"#,
    )]);

    let payment = client_for(&server)
        .get_terminal_payment(PAYMENT_ID, None)
        .expect("a read");

    assert!(payment.is_final());
    assert_eq!(payment.claimed_at.as_deref(), Some("2026-12-02T10:00:05Z"));
    assert_eq!(
        payment.completed_at.as_deref(),
        Some("2026-12-02T10:00:40Z")
    );
    let result = payment.result.expect("a result");
    assert_eq!(result.result_code.as_deref(), Some("00"));
    assert_eq!(result.authorization_code.as_deref(), Some("123456"));
    assert_eq!(result.masked_pan.as_deref(), Some("411111******1111"));
    assert_eq!(result.card_scheme.as_deref(), Some("VISA"));
    assert_eq!(result.terminal_transaction_id.as_deref(), Some("tt-9"));
    assert_eq!(result.message.as_deref(), Some("APPROVED"));
    let transaction = payment.transaction.expect("a linked transaction");
    assert_eq!(transaction.id, "11111111-1111-4111-8111-111111111111");
    assert_eq!(transaction.status, status::SUCCEEDED);
    assert_eq!(transaction.linked_at, "2026-12-02T10:00:41Z");
}

#[test]
fn an_empty_result_object_parses_on_an_unknown_payment() {
    let server = MockServer::start(vec![payment_reply(200, "unknown", r#","result":{}"#)]);

    let payment = client_for(&server)
        .get_terminal_payment(PAYMENT_ID, None)
        .expect("a read");

    assert_eq!(payment.status, terminal_payment_status::UNKNOWN);
    let result = payment.result.expect("an empty object is still a result");
    assert_eq!(result.result_code, None);
    assert_eq!(result.message, None);
}

#[test]
fn an_unrecognised_status_passes_through_and_is_not_final() {
    let server = MockServer::start(vec![payment_reply(200, "refunded_later", "")]);

    let payment = client_for(&server)
        .get_terminal_payment(PAYMENT_ID, None)
        .expect("an unknown status is not an error");

    assert_eq!(payment.status, "refunded_later");
    assert!(!payment.is_final());
}

#[test]
fn a_2xx_body_without_a_status_or_an_id_is_an_unexpected_response() {
    for data in [
        // No status.
        format!(r#"{{"id":"{PAYMENT_ID}","tid":"T0001234"}}"#),
        // A status that is not a string.
        format!(r#"{{"id":"{PAYMENT_ID}","status":3}}"#),
        // No id.
        r#"{"status":"pending"}"#.to_string(),
    ] {
        for http_status in [200, 201] {
            let server = MockServer::start(vec![Reply::Json(
                http_status,
                format!(r#"{{"success":true,"data":{data},"metadata":{{}}}}"#),
            )]);
            let client = client_for(&server);

            let created = client.create_terminal_payment(&request()).unwrap_err();
            let read = client.get_terminal_payment(PAYMENT_ID, None).unwrap_err();
            for error in [created, read] {
                assert!(
                    matches!(
                        &error,
                        Error::Api { status, code: None, .. } if *status == http_status
                    ),
                    "{data}: {error:?}"
                );
            }
        }
    }
}

#[test]
fn the_wait_helper_loops_until_final_and_returns_unknown_without_an_error() {
    let server = MockServer::start(vec![
        payment_reply(200, "pending", ""),
        payment_reply(200, "claimed", ""),
        payment_reply(200, "unknown", r#","result":{}"#),
        // Never reached: the helper stops at the first final status.
        payment_reply(200, "approved", ""),
    ]);
    let (client, waits) = recording_client(&server);

    let payment = client
        .wait_for_terminal_payment(PAYMENT_ID, &WaitForTerminalPaymentOptions::default())
        .expect("unknown is a result, not an error");

    assert_eq!(payment.status, terminal_payment_status::UNKNOWN);
    let requests = server.requests();
    assert_eq!(requests.len(), 3, "one read per status until the final one");
    // Each read is a long poll of the longest hold.
    for recorded in &requests {
        assert_eq!(
            recorded.path,
            format!("/api{}?waitSeconds=25", payment_path())
        );
    }
    // The two reads that came back at once were followed by the minimum pause.
    assert_eq!(waits.all(), vec![Duration::from_secs(1); 2]);
}

#[test]
fn the_wait_helper_returns_every_other_final_status_as_a_result() {
    for status in ["approved", "declined", "cancelled", "expired"] {
        let server = MockServer::start(vec![payment_reply(200, status, "")]);

        let payment = client_for(&server)
            .wait_for_terminal_payment(PAYMENT_ID, &WaitForTerminalPaymentOptions::default())
            .unwrap_or_else(|error| panic!("{status} must not be an error: {error:?}"));

        assert_eq!(payment.status, status);
        assert_eq!(server.requests().len(), 1);
    }
}

#[test]
fn the_wait_helper_with_a_limit_of_zero_reads_once_and_answers_the_last_payment() {
    let server = MockServer::start(vec![payment_reply(200, "pending", "")]);

    let payment = client_for(&server)
        .wait_for_terminal_payment(
            PAYMENT_ID,
            &WaitForTerminalPaymentOptions {
                give_up_after: Duration::ZERO,
            },
        )
        .expect("the limit is not an error");

    assert_eq!(payment.status, terminal_payment_status::PENDING);
    assert!(!payment.is_final());
    let recorded = server.only_request();
    assert_eq!(
        recorded.path,
        format!("/api{}?waitSeconds=0", payment_path())
    );
}

#[test]
fn the_wait_helper_stops_at_its_limit_with_the_last_payment_read() {
    let server = MockServer::start(vec![payment_reply(200, "claimed", "")]);
    let slept = Waits::default();
    let recorder = slept.clone();
    // Sleeps for real, so the limit passes: the pause is capped at what is left.
    let client = Client::builder(KEY_ID, SECRET)
        .base_url(server.base_url())
        .retry_sleep(move |delay| {
            recorder.0.lock().unwrap().push(delay);
            std::thread::sleep(delay);
        })
        .build()
        .expect("valid credentials");

    let started = Instant::now();
    let payment = client
        .wait_for_terminal_payment(
            PAYMENT_ID,
            &WaitForTerminalPaymentOptions {
                give_up_after: Duration::from_millis(200),
            },
        )
        .expect("the limit is not an error");

    assert_eq!(payment.status, terminal_payment_status::CLAIMED);
    assert!(!payment.is_final());
    assert!(started.elapsed() < Duration::from_secs(5));
    assert!(
        server.requests().len() >= 2,
        "it read again after the pause"
    );
    for delay in slept.all() {
        assert!(delay <= Duration::from_millis(200), "{delay:?}");
    }
}

#[test]
fn a_read_that_fails_in_the_middle_of_the_wait_propagates_its_error() {
    let server = MockServer::start(vec![
        payment_reply(200, "pending", ""),
        Reply::error_envelope(404, "TERMINAL_PAYMENT_NOT_FOUND", "no such payment"),
    ]);

    let error = client_for(&server)
        .wait_for_terminal_payment(PAYMENT_ID, &WaitForTerminalPaymentOptions::default())
        .unwrap_err();

    assert!(
        matches!(
            &error,
            Error::Api { status: 404, code: Some(code), .. }
                if code == terminal_payment_error_code::TERMINAL_PAYMENT_NOT_FOUND
        ),
        "{error:?}"
    );
}

#[test]
fn a_busy_terminal_surfaces_with_its_code_and_is_sent_once() {
    let server = MockServer::start(vec![Reply::error_envelope(
        409,
        "TERMINAL_BUSY",
        "another request is on this terminal",
    )]);

    let error = client_for(&server)
        .create_terminal_payment(&request())
        .unwrap_err();

    assert!(
        matches!(
            &error,
            Error::Api { status: 409, code: Some(code), .. }
                if code == terminal_payment_error_code::TERMINAL_BUSY
        ),
        "{error:?}"
    );
    assert_eq!(error.code(), Some("TERMINAL_BUSY"));
    assert!(!error.is_retryable());
    assert_eq!(server.requests().len(), 1, "a 409 is never retried");
    assert_eq!(
        terminal_payment_error_code::retry_window_seconds("TERMINAL_BUSY"),
        Some(390)
    );
}

#[test]
fn the_other_409_codes_are_sent_once_too() {
    for code in [
        "TERMINAL_NOT_IN_POS_MODE",
        "TERMINAL_PAYMENT_NO_DEVICE",
        "TERMINAL_PAYMENT_MULTIPLE_DEVICES",
        "TERMINAL_PAYMENT_DEVICE_OFFLINE",
    ] {
        let server = MockServer::start(vec![Reply::error_envelope(409, code, "refused")]);

        let error = client_for(&server)
            .create_terminal_payment(&request())
            .unwrap_err();

        assert_eq!(error.code(), Some(code));
        assert_eq!(error.http_status(), Some(409));
        assert_eq!(server.requests().len(), 1, "{code}");
    }
}

#[test]
fn service_unavailable_is_retried_with_the_same_key_and_body() {
    let server = MockServer::start(vec![
        Reply::error_envelope(503, "SERVICE_UNAVAILABLE", "try again"),
        payment_reply(201, "pending", ""),
    ]);

    let payment = client_for(&server)
        .create_terminal_payment(&request())
        .expect("the retry lands");

    assert_eq!(payment.id, PAYMENT_ID);
    let requests = server.requests();
    assert_eq!(requests.len(), 2);
    assert_eq!(requests[0].body, requests[1].body);
    assert_eq!(requests[0].header("Idempotency-Key"), Some(SALE_KEY));
    assert_eq!(requests[1].header("Idempotency-Key"), Some(SALE_KEY));
    assert_signature_matches(&requests[1], TERMINAL_PAYMENTS_PATH, SALE_KEY);
}

#[test]
fn service_unavailable_after_the_retries_is_a_transport_error() {
    let server = MockServer::start(vec![Reply::error_envelope(
        503,
        "SERVICE_UNAVAILABLE",
        "try again",
    )]);

    let error = client_for(&server)
        .create_terminal_payment(&request())
        .unwrap_err();

    assert!(matches!(error, Error::Transport { .. }), "{error:?}");
    assert_eq!(error.code(), Some("SERVICE_UNAVAILABLE"));
    assert_eq!(server.requests().len(), 3, "one call and two retries");
}

#[test]
fn a_cancelled_payment_exposes_its_cancel_reason_on_a_read_and_a_replay() {
    let cancelled = |http_status| {
        payment_reply(
            http_status,
            "cancelled",
            r#","cancelReason":"TERMINAL_PAYMENT_DEVICE_OFFLINE""#,
        )
    };
    let server = MockServer::start(vec![cancelled(200), cancelled(200)]);
    let client = client_for(&server);

    let replay = client.create_terminal_payment(&request()).unwrap();
    let read = client.get_terminal_payment(PAYMENT_ID, None).unwrap();

    for payment in [replay, read] {
        assert_eq!(
            payment.cancel_reason.as_deref(),
            Some(terminal_payment_error_code::TERMINAL_PAYMENT_DEVICE_OFFLINE)
        );
        assert!(terminal_payment_error_code::retry_with_new_key(
            payment.cancel_reason.as_deref().unwrap()
        ));
    }
}

#[test]
fn a_payment_without_a_usable_cancel_reason_has_none() {
    let server = MockServer::start(vec![
        payment_reply(200, "claimed", ""),
        payment_reply(200, "cancelled", r#","cancelReason":null"#),
        payment_reply(200, "cancelled", r#","cancelReason":7"#),
    ]);
    let client = client_for(&server);

    for _ in 0..3 {
        let payment = client.get_terminal_payment(PAYMENT_ID, None).unwrap();
        assert_eq!(payment.cancel_reason, None);
    }
}

#[test]
fn only_the_two_retryable_codes_say_retry_with_a_new_key() {
    for code in terminal_payment_error_code::ALL {
        let expected = matches!(
            code,
            "TERMINAL_PAYMENT_DEVICE_OFFLINE" | "IDENTITY_UNAVAILABLE"
        );
        assert_eq!(
            terminal_payment_error_code::retry_with_new_key(code),
            expected,
            "{code}"
        );
    }
    assert!(!terminal_payment_error_code::retry_with_new_key(
        "SOMETHING_NEW"
    ));
}

#[test]
fn identity_unavailable_is_the_routes_own_answer_and_is_not_retried() {
    let server = MockServer::start(vec![
        Reply::error_envelope(
            503,
            "IDENTITY_UNAVAILABLE",
            "the terminal could not be reached",
        ),
        payment_reply(201, "pending", ""),
    ]);

    let error = client_for(&server)
        .create_terminal_payment(&request())
        .unwrap_err();

    // Not a transport error: that would advise the same key, and a retry needs a NEW key.
    assert!(
        matches!(
            &error,
            Error::Api { status: 503, code: Some(code), .. }
                if code == terminal_payment_error_code::IDENTITY_UNAVAILABLE
        ),
        "{error:?}"
    );
    assert!(!error.is_retryable());
    assert_eq!(server.requests().len(), 1);
}

#[test]
fn the_403_codes_are_forbidden_errors_with_a_clear_message() {
    let server = MockServer::start(vec![Reply::error_envelope(
        403,
        "TERMINAL_PAYMENTS_NOT_ENABLED",
        "not enabled",
    )]);
    let error = client_for(&server)
        .create_terminal_payment(&request())
        .unwrap_err();
    match &error {
        Error::Forbidden { code, message, .. } => {
            assert_eq!(code, "TERMINAL_PAYMENTS_NOT_ENABLED");
            assert!(message.contains("Owner or Admin"), "{message}");
            assert!(message.contains("Nothing was created"), "{message}");
        }
        other => panic!("expected Forbidden, got {other:?}"),
    }
    assert_eq!(server.requests().len(), 1);

    let server = MockServer::start(vec![Reply::error_envelope(
        403,
        "INSUFFICIENT_SCOPE",
        "needs terminal-payments",
    )]);
    let error = client_for(&server)
        .get_terminal_payment(PAYMENT_ID, None)
        .unwrap_err();
    assert!(
        matches!(&error, Error::Forbidden { code, .. } if code == "INSUFFICIENT_SCOPE"),
        "{error:?}"
    );
}

#[test]
fn a_plain_404_with_no_code_stays_the_generic_api_error() {
    let server = MockServer::start(vec![Reply::Json(404, "{}".to_string())]);

    let error = client_for(&server)
        .create_terminal_payment(&request())
        .unwrap_err();

    assert!(
        matches!(
            &error,
            Error::Api {
                status: 404,
                code: None,
                ..
            }
        ),
        "{error:?}"
    );
}

#[test]
fn the_coded_4xx_answers_keep_their_status_and_code() {
    for (status, code) in [
        (404, "TERMINAL_NOT_FOUND"),
        (422, "TERMINAL_PAYMENT_CURRENCY_MISMATCH"),
        (400, "INVALID_CURRENCY"),
        (400, "IDEMPOTENCY_KEY_REQUIRED"),
        (422, "IDEMPOTENCY_KEY_REUSED"),
    ] {
        let server = MockServer::start(vec![Reply::error_envelope(status, code, "refused")]);

        let error = client_for(&server)
            .create_terminal_payment(&request())
            .unwrap_err();

        assert_eq!(error.code(), Some(code));
        assert_eq!(error.http_status(), Some(status));
        assert_eq!(server.requests().len(), 1, "{code}");
    }
}

#[test]
fn a_long_poll_is_not_cut_by_a_small_client_timeout() {
    // The answer takes 1.5 s. The client's timeout is 1 s, and the read asks to wait.
    let delayed = || {
        MockServer::start(vec![Reply::Delayed(
            Duration::from_millis(1500),
            Box::new(payment_reply(200, "approved", "")),
        )])
    };
    let client = |server: &MockServer| {
        Client::builder(KEY_ID, SECRET)
            .base_url(server.base_url())
            .timeout(Duration::from_secs(1))
            .max_retries(0)
            .build()
            .expect("valid credentials")
    };

    let server = delayed();
    let payment = client(&server)
        .get_terminal_payment(PAYMENT_ID, Some(2))
        .expect("the long poll waits at least wait_seconds plus 10 seconds");
    assert_eq!(payment.status, terminal_payment_status::APPROVED);

    // The floor is for the read with wait_seconds only: the same delay on a read
    // that does not wait is still cut by the client's timeout.
    let server = delayed();
    let error = client(&server)
        .get_terminal_payment(PAYMENT_ID, None)
        .unwrap_err();
    assert!(matches!(error, Error::Transport { .. }), "{error:?}");
}

#[test]
fn a_retried_long_poll_keeps_the_timeout_floor() {
    // The first attempt gets a 503 and is retried. The second answers after 1.5 s,
    // later than the client's 1 s timeout but inside wait_seconds plus 10 seconds.
    let server = MockServer::start(vec![
        Reply::error_envelope(503, "SERVICE_UNAVAILABLE", "try again"),
        Reply::Delayed(
            Duration::from_millis(1500),
            Box::new(payment_reply(200, "approved", "")),
        ),
    ]);
    let client = Client::builder(KEY_ID, SECRET)
        .base_url(server.base_url())
        .timeout(Duration::from_secs(1))
        .retry_sleep(|_| {})
        .build()
        .expect("valid credentials");

    let payment = client
        .get_terminal_payment(PAYMENT_ID, Some(2))
        .expect("the retry keeps the floor and is not cut at 1 s");

    assert_eq!(payment.status, terminal_payment_status::APPROVED);
    assert_eq!(server.requests().len(), 2, "one 503, then the retry");
}

#[test]
fn the_constants_are_pinned_against_the_fixture() {
    let contract = contract();
    let strings = |value: &Value| -> Vec<String> {
        value
            .as_array()
            .expect("an array")
            .iter()
            .map(|item| item.as_str().expect("a string").to_string())
            .collect()
    };

    let statuses: Vec<String> = contract["statuses"]
        .as_array()
        .expect("statuses")
        .iter()
        .map(|status| status["value"].as_str().expect("value").to_string())
        .collect();
    assert_eq!(statuses.len(), 7);
    assert_eq!(terminal_payment_status::ALL.to_vec(), statuses);

    let final_statuses = strings(&contract["finalStatuses"]);
    assert_eq!(final_statuses.len(), 5);
    assert_eq!(terminal_payment_status::FINAL.to_vec(), final_statuses);

    let codes: Vec<String> = contract["outcomes"]
        .as_array()
        .expect("outcomes")
        .iter()
        .map(|outcome| outcome["code"].as_str().expect("code").to_string())
        .collect();
    assert_eq!(codes.len(), 15);
    assert_eq!(terminal_payment_error_code::ALL.to_vec(), codes);

    assert_eq!(contract["createPath"], TERMINAL_PAYMENTS_PATH);
    assert_eq!(
        contract["statusPathTemplate"],
        format!("{TERMINAL_PAYMENTS_PATH}/{{id}}")
    );
    assert_eq!(contract["createSuccessHttpStatus"], 201);
    assert_eq!(contract["maxWaitSeconds"], 25);
    // 90 s to claim, 300 s for the result, plus a margin: the wait helper's default.
    let window = contract["claimWindowSeconds"].as_u64().unwrap()
        + contract["resultWindowSeconds"].as_u64().unwrap();
    assert!(WaitForTerminalPaymentOptions::default().give_up_after > Duration::from_secs(window));

    // The retry windows come from the contract's outcomes, not from the crate.
    for outcome in contract["outcomes"].as_array().unwrap() {
        let code = outcome["code"].as_str().unwrap();
        assert_eq!(
            terminal_payment_error_code::retry_window_seconds(code),
            outcome["retryStopAfterSeconds"].as_u64(),
            "{code}"
        );
        assert_eq!(
            terminal_payment_error_code::retry_with_new_key(code),
            outcome["retryWithNewKey"].as_bool().unwrap_or(false),
            "{code}"
        );
    }
}

#[test]
fn the_terminal_statuses_are_not_added_to_the_online_vocabulary() {
    // `cancelled` is in both lists, with another meaning. Nothing else may leak over.
    for value in ["claimed", "approved", "declined", "unknown", "expired"] {
        assert!(
            !dominaite::status::ALL.contains(&value),
            "{value} must not join the checkout statuses"
        );
    }
    assert!(dominaite::status::ALL.contains(&"cancelled"));
    assert!(terminal_payment_status::ALL.contains(&"cancelled"));
}

fn payment_event(data_tail: &str) -> WebhookEvent {
    WebhookEvent::parse(&format!(
        r#"{{"id":"7f9c24e5-1d1f-4c0a-9b6c-2f3a4d5e6f70","type":"payment.succeeded","apiVersion":"2026-09-25","createdAt":"2026-12-02T10:00:00Z","data":{{"transactionId":"11111111-1111-4111-8111-111111111111","status":"succeeded"{data_tail}}}}}"#
    ))
    .expect("a valid envelope")
}

fn data_of(event: &WebhookEvent) -> PaymentEventData {
    event.payment_data().expect("typed payment data")
}

#[test]
fn a_payment_event_of_a_terminal_sale_carries_terminal_payment_and_parses_without_it() {
    let with_object = payment_event(&format!(
        r#","terminalPayment":{{"id":"{PAYMENT_ID}","reference":"receipt-1042","terminalReference":"TP0123456789ABCDEF"}}"#
    ));
    let terminal_payment = data_of(&with_object)
        .terminal_payment
        .expect("the terminalPayment object");
    assert_eq!(terminal_payment.id.as_deref(), Some(PAYMENT_ID));
    assert_eq!(terminal_payment.reference.as_deref(), Some("receipt-1042"));
    assert_eq!(
        terminal_payment.terminal_reference.as_deref(),
        Some("TP0123456789ABCDEF")
    );

    // The reference is null when the register sent none.
    let no_reference = payment_event(&format!(
        r#","terminalPayment":{{"id":"{PAYMENT_ID}","reference":null,"terminalReference":"TP0123456789ABCDEF"}}"#
    ));
    assert_eq!(
        data_of(&no_reference).terminal_payment.map(|t| t.reference),
        Some(None)
    );

    // Absent on every other event, and an explicit null reads the same.
    assert_eq!(data_of(&payment_event("")).terminal_payment, None);
    assert_eq!(
        data_of(&payment_event(r#","terminalPayment":null"#)).terminal_payment,
        None
    );
}

#[test]
fn a_terminal_payment_object_with_null_members_still_types_the_whole_event() {
    // Webhooks send explicit nulls, and every member of the object is optional.
    let event = WebhookEvent::parse(&format!(
        r#"{{"id":"7f9c24e5-1d1f-4c0a-9b6c-2f3a4d5e6f70","type":"payment.failed","apiVersion":"2026-09-25","createdAt":"2026-12-02T10:00:00Z","data":{{"transactionId":"11111111-1111-4111-8111-111111111111","status":"failed","terminalPayment":{{"id":"{PAYMENT_ID}","reference":null,"terminalReference":null}}}}}}"#
    ))
    .expect("a valid envelope");

    let data = event.payment_data().expect("typed payment data");
    assert_eq!(data.transaction_id, "11111111-1111-4111-8111-111111111111");
    assert_eq!(data.status, "failed");
    let terminal_payment = data.terminal_payment.expect("the terminalPayment object");
    assert_eq!(terminal_payment.id.as_deref(), Some(PAYMENT_ID));
    assert_eq!(terminal_payment.reference, None);
    assert_eq!(terminal_payment.terminal_reference, None);

    let all_null = WebhookEvent::parse(
        r#"{"id":"7f9c24e5-1d1f-4c0a-9b6c-2f3a4d5e6f70","type":"payment.failed","apiVersion":"2026-09-25","createdAt":"2026-12-02T10:00:00Z","data":{"transactionId":"t","status":"failed","terminalPayment":{"id":null,"reference":null,"terminalReference":null}}}"#,
    )
    .unwrap();
    let empty = all_null.payment_data().expect("typed").terminal_payment;
    assert_eq!(empty.expect("object").id, None);
}
