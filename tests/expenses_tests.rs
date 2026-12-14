mod common;

use axum::body::Body;
use axum::http::StatusCode;
use tower::ServiceExt;

#[tokio::test]
async fn test_upload_csv() {
    let (app, state) = common::create_test_app_with_state().await;
    common::seed_fixture_rates(&state, rust_decimal::dec!(2.8230)).await;
    let (token, _user_id) = common::register_and_login(&state).await;

    let csv_content = include_str!("fixtures/monefy.csv");

    let boundary = "test-boundary-12345";
    let body = format!(
        "--{boundary}\r\n\
         Content-Disposition: form-data; name=\"file\"; filename=\"monefy.csv\"\r\n\
         Content-Type: text/csv\r\n\
         \r\n\
         {csv_content}\r\n\
         --{boundary}--\r\n"
    );

    let res = app
        .clone()
        .oneshot(
            axum::http::Request::builder()
                .method("POST")
                .uri("/api/expenses/upload")
                .header("authorization", common::auth_header(&token))
                .header(
                    "content-type",
                    format!("multipart/form-data; boundary={boundary}"),
                )
                .body(Body::from(body))
                .unwrap(),
        )
        .await
        .unwrap();

    assert_eq!(res.status(), StatusCode::CREATED);
    let body: serde_json::Value = serde_json::from_slice(
        &axum::body::to_bytes(res.into_body(), usize::MAX)
            .await
            .unwrap(),
    )
    .unwrap();
    assert_eq!(body["imported"].as_u64().unwrap(), 41);
    assert_eq!(body["converted"].as_u64().unwrap(), 40);
    assert_eq!(body["skipped"].as_u64().unwrap(), 0);
}

async fn upload_fixture(app: &axum::Router, token: &str) -> serde_json::Value {
    let csv_content = include_str!("fixtures/monefy.csv");
    let boundary = "test-boundary-dedup";
    let body = format!(
        "--{boundary}\r\n\
         Content-Disposition: form-data; name=\"file\"; filename=\"monefy.csv\"\r\n\
         Content-Type: text/csv\r\n\
         \r\n\
         {csv_content}\r\n\
         --{boundary}--\r\n"
    );

    let res = app
        .clone()
        .oneshot(
            axum::http::Request::builder()
                .method("POST")
                .uri("/api/expenses/upload")
                .header("authorization", common::auth_header(token))
                .header(
                    "content-type",
                    format!("multipart/form-data; boundary={boundary}"),
                )
                .body(Body::from(body))
                .unwrap(),
        )
        .await
        .unwrap();

    assert_eq!(res.status(), StatusCode::CREATED);
    serde_json::from_slice(
        &axum::body::to_bytes(res.into_body(), usize::MAX)
            .await
            .unwrap(),
    )
    .unwrap()
}

async fn upload_bytes(
    app: &axum::Router,
    token: &str,
    filename: &str,
    content_type: &str,
    data: &[u8],
) -> serde_json::Value {
    let boundary = "test-boundary-helper";
    let mut body = format!(
        "--{boundary}\r\n\
         Content-Disposition: form-data; name=\"file\"; filename=\"{filename}\"\r\n\
         Content-Type: {content_type}\r\n\
         \r\n"
    )
    .into_bytes();
    body.extend_from_slice(data);
    body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());

    let res = app
        .clone()
        .oneshot(
            axum::http::Request::builder()
                .method("POST")
                .uri("/api/expenses/upload")
                .header("authorization", common::auth_header(token))
                .header(
                    "content-type",
                    format!("multipart/form-data; boundary={boundary}"),
                )
                .body(Body::from(body))
                .unwrap(),
        )
        .await
        .unwrap();

    assert_eq!(res.status(), StatusCode::CREATED);
    serde_json::from_slice(
        &axum::body::to_bytes(res.into_body(), usize::MAX)
            .await
            .unwrap(),
    )
    .unwrap()
}

async fn get_json(app: &axum::Router, token: &str, uri: &str) -> (StatusCode, serde_json::Value) {
    let res = app
        .clone()
        .oneshot(
            axum::http::Request::builder()
                .method("GET")
                .uri(uri)
                .header("authorization", common::auth_header(token))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    let status = res.status();
    let body = serde_json::from_slice(
        &axum::body::to_bytes(res.into_body(), usize::MAX)
            .await
            .unwrap(),
    )
    .unwrap();
    (status, body)
}

async fn put_json(
    app: &axum::Router,
    token: &str,
    uri: &str,
    value: serde_json::Value,
) -> (StatusCode, serde_json::Value) {
    let res = app
        .clone()
        .oneshot(
            axum::http::Request::builder()
                .method("PUT")
                .uri(uri)
                .header("authorization", common::auth_header(token))
                .header("content-type", "application/json")
                .body(Body::from(value.to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    let status = res.status();
    let body = serde_json::from_slice(
        &axum::body::to_bytes(res.into_body(), usize::MAX)
            .await
            .unwrap(),
    )
    .unwrap();
    (status, body)
}

#[tokio::test]
async fn test_upload_csv_twice_second_is_all_duplicates() {
    let (app, state) = common::create_test_app_with_state().await;
    common::seed_fixture_rates(&state, rust_decimal::dec!(2.8230)).await;
    let (token, _user_id) = common::register_and_login(&state).await;

    let first = upload_fixture(&app, &token).await;
    assert_eq!(first["imported"].as_u64().unwrap(), 41);
    assert_eq!(first["duplicates"].as_u64().unwrap(), 0);
    assert_eq!(first["converted"].as_u64().unwrap(), 40);

    let second = upload_fixture(&app, &token).await;
    assert_eq!(second["imported"].as_u64().unwrap(), 0);
    assert_eq!(second["duplicates"].as_u64().unwrap(), 41);
    assert_eq!(second["converted"].as_u64().unwrap(), 0);
    assert_eq!(second["skipped"].as_u64().unwrap(), 0);

    let res = app
        .oneshot(
            axum::http::Request::builder()
                .method("GET")
                .uri("/api/expenses")
                .header("authorization", common::auth_header(&token))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    let body: serde_json::Value = serde_json::from_slice(
        &axum::body::to_bytes(res.into_body(), usize::MAX)
            .await
            .unwrap(),
    )
    .unwrap();
    assert_eq!(body["total"].as_u64().unwrap(), 41);
    assert_eq!(body["expenses"].as_array().unwrap().len(), 41);
    assert_eq!(body["expenses"][0]["amount"].as_str().unwrap(), "21.08");
    assert_eq!(body["expenses"][0]["account"].as_str().unwrap(), "payment_card");
    assert_eq!(body["expenses"][0]["kind"].as_str().unwrap(), "expense");
    assert!(
        body["expenses"]
            .as_array()
            .unwrap()
            .iter()
            .all(|e| e["amount"].as_str().is_some_and(|a| !a.starts_with('-')))
    );
    assert!(
        body["expenses"]
            .as_array()
            .unwrap()
            .iter()
            .all(|e| matches!(e["kind"].as_str(), Some("expense") | Some("income")))
    );
}

#[tokio::test]
async fn test_list_expenses_newest_first() {
    let (app, state) = common::create_test_app_with_state().await;
    let (token, _user_id) = common::register_and_login(&state).await;
    upload_fixture(&app, &token).await;

    let (_, body) = get_json(&app, &token, "/api/expenses").await;

    let expenses = body["expenses"].as_array().unwrap();
    assert_eq!(expenses[0]["date"].as_str().unwrap(), "2026-05-04");
    assert_eq!(expenses[0]["amount"].as_str().unwrap(), "21.08");
    let dates: Vec<&str> = expenses
        .iter()
        .map(|e| e["date"].as_str().unwrap())
        .collect();
    assert!(
        dates.windows(2).all(|w| w[0] >= w[1]),
        "dates must be non-increasing, got {:?}",
        dates
    );
}

#[tokio::test]
async fn test_list_expenses_description_filter() {
    let (app, state) = common::create_test_app_with_state().await;
    let (token, _user_id) = common::register_and_login(&state).await;
    upload_fixture(&app, &token).await;

    let (status, body) = get_json(&app, &token, "/api/expenses?description=grocery%20store").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["total"].as_u64().unwrap(), 10);
    let expenses = body["expenses"].as_array().unwrap();
    assert!(expenses
        .iter()
        .all(|e| e["description"].as_str().unwrap() == "Grocery store"));

    let (status, page2) = get_json(
        &app,
        &token,
        "/api/expenses?description=grocery%20store&page=2&per_page=3",
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(page2["page"].as_u64().unwrap(), 2);
    assert_eq!(page2["total"].as_u64().unwrap(), 10);
    let page2_rows = page2["expenses"].as_array().unwrap();
    assert_eq!(page2_rows.len(), 3);
    assert!(page2_rows
        .iter()
        .all(|e| e["description"].as_str().unwrap() == "Grocery store"));
}

#[tokio::test]
async fn test_upload_without_auth() {
    let app = common::create_test_app().await;

    let boundary = "test-boundary";
    let body = format!(
        "--{boundary}\r\n\
         Content-Disposition: form-data; name=\"file\"; filename=\"test.csv\"\r\n\
         Content-Type: text/csv\r\n\
         \r\n\
         date,account,category,amount,currency,converted amount,currency,description\r\n\
         4/22/2026,Cash,Food,-10,BYN,-10,BYN,Test\r\n\
         --{boundary}--\r\n"
    );

    let res = app
        .clone()
        .oneshot(
            axum::http::Request::builder()
                .method("POST")
                .uri("/api/expenses/upload")
                .header(
                    "content-type",
                    format!("multipart/form-data; boundary={boundary}"),
                )
                .body(Body::from(body))
                .unwrap(),
        )
        .await
        .unwrap();

    assert_eq!(res.status(), StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn test_list_expenses() {
    let (app, state) = common::create_test_app_with_state().await;
    let (token, _user_id) = common::register_and_login(&state).await;

    let res = app
        .clone()
        .oneshot(
            axum::http::Request::builder()
                .method("GET")
                .uri("/api/expenses")
                .header("authorization", common::auth_header(&token))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();

    assert_eq!(res.status(), StatusCode::OK);
}

#[tokio::test]
async fn test_list_expenses_with_category_filter() {
    let (app, state) = common::create_test_app_with_state().await;
    let (token, _user_id) = common::register_and_login(&state).await;

    let res = app
        .clone()
        .oneshot(
            axum::http::Request::builder()
                .method("GET")
                .uri("/api/expenses?category=Food")
                .header("authorization", common::auth_header(&token))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();

    assert_eq!(res.status(), StatusCode::OK);
}

#[tokio::test]
async fn test_upload_pdf_receipt() {
    let (app, state) = common::create_test_app_with_state().await;
    let (token, _user_id) = common::register_and_login(&state).await;
    let pdf = include_bytes!("fixtures/check.pdf");

    let body = upload_bytes(&app, &token, "check.pdf", "application/pdf", pdf).await;

    assert_eq!(body["status"].as_str().unwrap(), "pending");
    assert_eq!(body["date"].as_str().unwrap(), "2026-11-02");
    assert_eq!(body["total"].as_str().unwrap(), "11.51");
    assert_eq!(body["currency"].as_str().unwrap(), "BYN");
    assert_eq!(body["item_count"].as_u64().unwrap(), 4);
    assert!(body["expense_id"].is_null());
    assert_eq!(body["converted"].as_u64().unwrap(), 0);
    assert_eq!(body["skipped"].as_u64().unwrap(), 0);

    let (status, pending) = get_json(&app, &token, "/api/receipts/pending").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(pending["receipts"].as_array().unwrap().len(), 1);
}

#[tokio::test]
async fn test_upload_pdf_then_csv_attaches_receipt() {
    let (app, state) = common::create_test_app_with_state().await;
    common::seed_rate(
        &state,
        chrono::NaiveDate::from_ymd_opt(2026, 11, 2).unwrap(),
        rust_decimal::dec!(2.8230),
    )
    .await;
    let (token, _user_id) = common::register_and_login(&state).await;
    let pdf = include_bytes!("fixtures/check.pdf");

    upload_bytes(&app, &token, "check.pdf", "application/pdf", pdf).await;

    let csv = "\
date,account,category,amount,currency,converted amount,currency,description
11/2/2026,Payment card,Food,-11.51,BYN,-11.51,BYN,Euroopt
";
    let body = upload_bytes(&app, &token, "match.csv", "text/csv", csv.as_bytes()).await;
    assert_eq!(body["imported"].as_u64().unwrap(), 1);
    assert_eq!(body["receipts_attached"].as_u64().unwrap(), 1);
    assert_eq!(body["converted"].as_u64().unwrap(), 1);

    let (_, list) = get_json(&app, &token, "/api/expenses").await;
    let expense_id = list["expenses"][0]["id"].as_str().unwrap();

    let (status, receipt) = get_json(
        &app,
        &token,
        &format!("/api/expenses/{expense_id}/receipt"),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(receipt["total"].as_str().unwrap(), "11.51");
    assert_eq!(receipt["fiscal_id"].as_str().unwrap(), "0000000000000000000000A1");
    let items = receipt["items"].as_array().unwrap();
    assert_eq!(items.len(), 4);
    assert!(items[0].get("receipt_id").is_none());
    assert_eq!(items[0]["name"].as_str().unwrap(), "Яблоко РБ 1кг");
    assert_eq!(items[0]["unit_price"].as_str().unwrap(), "1.16");
    assert_eq!(items[0]["quantity"].as_str().unwrap(), "1.072");

    let (_, pending) = get_json(&app, &token, "/api/receipts/pending").await;
    assert_eq!(pending["receipts"].as_array().unwrap().len(), 0);
}

#[tokio::test]
async fn test_upload_same_pdf_twice_is_duplicate() {
    let (app, state) = common::create_test_app_with_state().await;
    let (token, _user_id) = common::register_and_login(&state).await;
    let pdf = include_bytes!("fixtures/check.pdf");

    let first = upload_bytes(&app, &token, "check.pdf", "application/pdf", pdf).await;
    assert_eq!(first["status"].as_str().unwrap(), "pending");

    let second = upload_bytes(&app, &token, "check.pdf", "application/pdf", pdf).await;
    assert_eq!(second["status"].as_str().unwrap(), "duplicate");
    assert!(second["expense_id"].is_null());
}

#[tokio::test]
async fn test_get_expense_receipt_without_receipt_is_404() {
    let (app, state) = common::create_test_app_with_state().await;
    common::seed_rate(
        &state,
        chrono::NaiveDate::from_ymd_opt(2026, 11, 2).unwrap(),
        rust_decimal::dec!(2.8230),
    )
    .await;
    let (token, _user_id) = common::register_and_login(&state).await;
    let csv = "\
date,account,category,amount,currency,converted amount,currency,description
11/2/2026,Payment card,Food,-11.51,BYN,-11.51,BYN,Euroopt
";
    upload_bytes(&app, &token, "match.csv", "text/csv", csv.as_bytes()).await;

    let (_, list) = get_json(&app, &token, "/api/expenses").await;
    let expense_id = list["expenses"][0]["id"].as_str().unwrap();

    let (status, _) = get_json(
        &app,
        &token,
        &format!("/api/expenses/{expense_id}/receipt"),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn test_upload_corrupt_pdf_returns_bad_request() {
    let (app, state) = common::create_test_app_with_state().await;
    let (token, _user_id) = common::register_and_login(&state).await;

    let pdf = b"%PDF- definitely corrupt";
    let boundary = "test-boundary-corrupt-pdf";
    let mut body = format!(
        "--{boundary}\r\n\
         Content-Disposition: form-data; name=\"file\"; filename=\"corrupt.pdf\"\r\n\
         Content-Type: application/pdf\r\n\
         \r\n"
    )
    .into_bytes();
    body.extend_from_slice(pdf);
    body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());

    let res = app
        .oneshot(
            axum::http::Request::builder()
                .method("POST")
                .uri("/api/expenses/upload")
                .header("authorization", common::auth_header(&token))
                .header(
                    "content-type",
                    format!("multipart/form-data; boundary={boundary}"),
                )
                .body(Body::from(body))
                .unwrap(),
        )
        .await
        .unwrap();

    assert_eq!(res.status(), StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn test_upload_rejects_non_finite_amount() {
    let (app, state) = common::create_test_app_with_state().await;
    let (token, _user_id) = common::register_and_login(&state).await;

    let boundary = "test-boundary-nan";
    let body = format!(
        "--{boundary}\r\n\
         Content-Disposition: form-data; name=\"file\"; filename=\"nan.csv\"\r\n\
         Content-Type: text/csv\r\n\
         \r\n\
         date,account,category,amount,currency,converted amount,currency,description\r\n\
         4/22/2026,Cash,Food,NaN,BYN,NaN,BYN,Test\r\n\
         --{boundary}--\r\n"
    );

    let res = app
        .oneshot(
            axum::http::Request::builder()
                .method("POST")
                .uri("/api/expenses/upload")
                .header("authorization", common::auth_header(&token))
                .header(
                    "content-type",
                    format!("multipart/form-data; boundary={boundary}"),
                )
                .body(Body::from(body))
                .unwrap(),
        )
        .await
        .unwrap();

    assert_eq!(res.status(), StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn test_upload_html_receipt() {
    let (app, state) = common::create_test_app_with_state().await;
    let (token, _user_id) = common::register_and_login(&state).await;
    let html = include_bytes!("fixtures/check3.html");

    let body = upload_bytes(&app, &token, "check3.html", "text/html", html).await;

    assert_eq!(body["status"].as_str().unwrap(), "pending");
    assert_eq!(body["date"].as_str().unwrap(), "2026-09-15");
    assert_eq!(body["total"].as_str().unwrap(), "13.76");
    assert_eq!(body["currency"].as_str().unwrap(), "BYN");
    assert_eq!(body["item_count"].as_u64().unwrap(), 6);
    assert!(body["expense_id"].is_null());
    assert_eq!(body["converted"].as_u64().unwrap(), 0);

    let (status, pending) = get_json(&app, &token, "/api/receipts/pending").await;
    assert_eq!(status, StatusCode::OK);
    let receipts = pending["receipts"].as_array().unwrap();
    assert_eq!(receipts.len(), 1);
    assert_eq!(
        receipts[0]["fiscal_id"].as_str().unwrap(),
        "0000000000000000000000A3"
    );
    let items = receipts[0]["items"].as_array().unwrap();
    assert_eq!(items.len(), 6);
    assert_eq!(items[0]["code"].as_str().unwrap(), "");
    assert_eq!(items[0]["quantity"].as_str().unwrap(), "1.000");
}

#[tokio::test]
#[ignore = "needs the built detally-ocr engine (macOS)"]
async fn live_ocr_web_upload_photo_receipt() {
    let (app, state) = common::create_test_app_with_state().await;
    let (token, _user_id) = common::register_and_login(&state).await;
    let image = include_bytes!("fixtures/check_photo.png");

    let body = upload_bytes(&app, &token, "check_photo.png", "image/png", image).await;

    assert_eq!(body["status"].as_str().unwrap(), "pending");
    assert_eq!(body["date"].as_str().unwrap(), "2026-11-02");
    assert_eq!(body["total"].as_str().unwrap(), "11.51");
    assert_eq!(body["currency"].as_str().unwrap(), "BYN");
    assert_eq!(body["item_count"].as_u64().unwrap(), 4);
}

async fn post_receipt_url(
    app: &axum::Router,
    token: &str,
    url: &str,
) -> (StatusCode, serde_json::Value) {
    let res = app
        .clone()
        .oneshot(
            axum::http::Request::builder()
                .method("POST")
                .uri("/api/receipts/url")
                .header("authorization", common::auth_header(token))
                .header("content-type", "application/json")
                .body(Body::from(serde_json::json!({ "url": url }).to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    let status = res.status();
    let body = serde_json::from_slice(
        &axum::body::to_bytes(res.into_body(), usize::MAX)
            .await
            .unwrap(),
    )
    .unwrap();
    (status, body)
}

#[tokio::test]
async fn test_receipt_url_rejects_empty_and_non_http_schemes() {
    let (app, state) = common::create_test_app_with_state().await;
    let (token, _user_id) = common::register_and_login(&state).await;

    let (status, body) = post_receipt_url(&app, &token, "").await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(body["error"].as_str().unwrap().contains("must not be empty"));

    let (status, _) = post_receipt_url(&app, &token, "ftp://example.com/x.html").await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    let (status, _) = post_receipt_url(&app, &token, "file:///etc/passwd").await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn test_receipt_url_requires_auth() {
    let app = common::create_test_app().await;

    let res = app
        .oneshot(
            axum::http::Request::builder()
                .method("POST")
                .uri("/api/receipts/url")
                .header("content-type", "application/json")
                .body(Body::from(
                    serde_json::json!({ "url": "https://example.com/r.html" }).to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();

    assert_eq!(res.status(), StatusCode::UNAUTHORIZED);
}

async fn upload_one_expense(app: &axum::Router, token: &str) -> String {
    let csv = "date,account,category,amount,currency,converted amount,currency,description\n\
               4/22/2026,Cash,Food,-17.26,BYN,-17.26,BYN,\"Dried fruit \"\n";
    upload_bytes(app, token, "one.csv", "text/csv", csv.as_bytes()).await;
    let (_, list) = get_json(app, token, "/api/expenses").await;
    list["expenses"][0]["id"]
        .as_str()
        .unwrap()
        .to_string()
}

fn update_body(amount: &str, date: &str, currency: &str) -> serde_json::Value {
    serde_json::json!({
        "date": date,
        "account": "payment_card",
        "category": "Grocery",
        "amount": amount,
        "kind": "income",
        "currency": currency,
        "description": "edited",
    })
}

#[tokio::test]
async fn test_update_expense_recomputes_amount_usd() {
    let (app, state) = common::create_test_app_with_state().await;
    common::seed_rate(
        &state,
        chrono::NaiveDate::from_ymd_opt(2026, 4, 22).unwrap(),
        rust_decimal::dec!(2.8230),
    )
    .await;
    let (token, _user_id) = common::register_and_login(&state).await;
    let id = upload_one_expense(&app, &token).await;

    let (status, body) = put_json(
        &app,
        &token,
        &format!("/api/expenses/{id}"),
        update_body("20", "2026-04-22", "BYN"),
    )
    .await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["amount"], "20");
    assert_eq!(body["account"], "payment_card");
    assert_eq!(body["kind"], "income");
    assert_eq!(body["category"], "Grocery");
    assert_eq!(body["amount_usd"], "7.08");

    let (status, body) = put_json(
        &app,
        &token,
        &format!("/api/expenses/{id}"),
        update_body("20", "2026-03-01", "EUR"),
    )
    .await;

    assert_eq!(status, StatusCode::OK);
    assert!(body["amount_usd"].is_null());

    let (_, list) = get_json(&app, &token, "/api/expenses").await;
    assert_eq!(list["expenses"][0]["category"], "Grocery");
    assert_eq!(list["expenses"][0]["amount_usd"], serde_json::Value::Null);
}

#[tokio::test]
async fn test_update_missing_expense_returns_404() {
    let (app, state) = common::create_test_app_with_state().await;
    let (token, _user_id) = common::register_and_login(&state).await;

    let id = uuid::Uuid::new_v4();
    let (status, body) = put_json(
        &app,
        &token,
        &format!("/api/expenses/{id}"),
        update_body("20", "2026-04-22", "BYN"),
    )
    .await;

    assert_eq!(status, StatusCode::NOT_FOUND);
    assert!(body["error"].as_str().unwrap().contains("expense not found"));
}

#[tokio::test]
async fn test_update_expense_of_other_user_returns_404() {
    let (app, state) = common::create_test_app_with_state().await;
    common::seed_rate(
        &state,
        chrono::NaiveDate::from_ymd_opt(2026, 4, 22).unwrap(),
        rust_decimal::dec!(2.8230),
    )
    .await;
    let (token, _user_id) = common::register_and_login(&state).await;
    let id = upload_one_expense(&app, &token).await;

    let (other_token, _) = common::register_user(&state, "other@example.com", "password123").await;

    let (status, _) = put_json(
        &app,
        &other_token,
        &format!("/api/expenses/{id}"),
        update_body("20", "2026-04-22", "BYN"),
    )
    .await;

    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn test_update_rejects_non_positive_amount() {
    let (app, state) = common::create_test_app_with_state().await;
    let (token, _user_id) = common::register_and_login(&state).await;
    let id = uuid::Uuid::new_v4();

    for amount in ["0", "-5"] {
        let (status, body) = put_json(
            &app,
            &token,
            &format!("/api/expenses/{id}"),
            update_body(amount, "2026-04-22", "BYN"),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert!(body["error"]
            .as_str()
            .unwrap()
            .contains("amount must be positive"));
    }
}

#[tokio::test]
async fn test_update_requires_auth() {
    let app = common::create_test_app().await;
    let id = uuid::Uuid::new_v4();

    let res = app
        .oneshot(
            axum::http::Request::builder()
                .method("PUT")
                .uri(format!("/api/expenses/{id}"))
                .header("content-type", "application/json")
                .body(Body::from(update_body("20", "2026-04-22", "BYN").to_string()))
                .unwrap(),
        )
        .await
        .unwrap();

    assert_eq!(res.status(), StatusCode::UNAUTHORIZED);
}
