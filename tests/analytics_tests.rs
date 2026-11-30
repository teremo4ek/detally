mod common;

use axum::body::Body;
use axum::http::StatusCode;
use tower::ServiceExt;

async fn setup_with_expenses() -> (axum::Router, String, uuid::Uuid) {
    let (app, state) = common::create_test_app_with_state().await;
    common::seed_fixture_rates(&state, rust_decimal::dec!(2.8230)).await;
    let (token, user_id) = common::register_and_login(&state).await;

    let csv_content = include_str!("fixtures/monefy.csv");
    let boundary = "test-boundary-analytics";
    let body = format!(
        "--{boundary}\r\n\
         Content-Disposition: form-data; name=\"file\"; filename=\"monefy.csv\"\r\n\
         Content-Type: text/csv\r\n\
         \r\n\
         {csv_content}\r\n\
         --{boundary}--\r\n"
    );

    app.clone()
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

    (app, token, user_id)
}

#[tokio::test]
async fn test_summary() {
    let (app, token, _) = setup_with_expenses().await;

    let res = app
        .clone()
        .oneshot(
            axum::http::Request::builder()
                .method("GET")
                .uri("/api/analytics/summary")
                .header("authorization", common::auth_header(&token))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();

    assert_eq!(res.status(), StatusCode::OK);
    let body: serde_json::Value = serde_json::from_slice(
        &axum::body::to_bytes(res.into_body(), usize::MAX)
            .await
            .unwrap(),
    )
    .unwrap();
    assert_eq!(body["total_income"].as_str().unwrap(), "280.90");
    assert_eq!(body["total_expense"].as_str().unwrap(), "199.47");
    assert_eq!(body["net"].as_str().unwrap(), "81.43");
}

#[tokio::test]
async fn test_summary_with_description_filter() {
    let (app, token, _) = setup_with_expenses().await;

    let res = app
        .clone()
        .oneshot(
            axum::http::Request::builder()
                .method("GET")
                .uri("/api/analytics/summary?description=subSCRIPTION")
                .header("authorization", common::auth_header(&token))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();

    assert_eq!(res.status(), StatusCode::OK);
    let body: serde_json::Value = serde_json::from_slice(
        &axum::body::to_bytes(res.into_body(), usize::MAX)
            .await
            .unwrap(),
    )
    .unwrap();
    assert_eq!(body["total_income"].as_str().unwrap(), "0");
    assert_eq!(body["total_expense"].as_str().unwrap(), "3.54");
    assert_eq!(body["net"].as_str().unwrap(), "-3.54");
}

#[tokio::test]
async fn test_by_category() {
    let (app, token, _) = setup_with_expenses().await;

    let res = app
        .clone()
        .oneshot(
            axum::http::Request::builder()
                .method("GET")
                .uri("/api/analytics/by-category")
                .header("authorization", common::auth_header(&token))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();

    assert_eq!(res.status(), StatusCode::OK);
    let body: serde_json::Value = serde_json::from_slice(
        &axum::body::to_bytes(res.into_body(), usize::MAX)
            .await
            .unwrap(),
    )
    .unwrap();
    assert!(body.is_array());
    assert!(!body.as_array().unwrap().is_empty());
    assert_eq!(body[0]["category"].as_str().unwrap(), "Food");
    assert_eq!(body[0]["amount"].as_str().unwrap(), "308.63");
    assert!(body[0]["percentage"].is_string());
}

#[tokio::test]
async fn test_by_account() {
    let (app, token, _) = setup_with_expenses().await;

    let res = app
        .clone()
        .oneshot(
            axum::http::Request::builder()
                .method("GET")
                .uri("/api/analytics/by-account")
                .header("authorization", common::auth_header(&token))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();

    assert_eq!(res.status(), StatusCode::OK);
    let body: serde_json::Value = serde_json::from_slice(
        &axum::body::to_bytes(res.into_body(), usize::MAX)
            .await
            .unwrap(),
    )
    .unwrap();
    assert!(body.is_array());
    assert_eq!(body[0]["account"].as_str().unwrap(), "Payment card");
    assert_eq!(body[0]["income"].as_str().unwrap(), "793");
    assert_eq!(body[0]["expense"].as_str().unwrap(), "508.60");
    assert_eq!(body[1]["account"].as_str().unwrap(), "Cash");
    assert_eq!(body[1]["income"].as_str().unwrap(), "0");
    assert_eq!(body[1]["expense"].as_str().unwrap(), "50.57");
}

#[tokio::test]
async fn test_timeline() {
    let (app, token, _) = setup_with_expenses().await;

    let res = app
        .clone()
        .oneshot(
            axum::http::Request::builder()
                .method("GET")
                .uri("/api/analytics/timeline?group_by=day")
                .header("authorization", common::auth_header(&token))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();

    assert_eq!(res.status(), StatusCode::OK);
    let body: serde_json::Value = serde_json::from_slice(
        &axum::body::to_bytes(res.into_body(), usize::MAX)
            .await
            .unwrap(),
    )
    .unwrap();
    assert!(body.is_array());
}

async fn timeline_response(
    app: &axum::Router,
    token: &str,
    query: &str,
) -> (StatusCode, serde_json::Value) {
    let res = app
        .clone()
        .oneshot(
            axum::http::Request::builder()
                .method("GET")
                .uri(format!("/api/analytics/timeline{query}"))
                .header("authorization", common::auth_header(token))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();

    let status = res.status();
    let body: serde_json::Value = serde_json::from_slice(
        &axum::body::to_bytes(res.into_body(), usize::MAX)
            .await
            .unwrap(),
    )
    .unwrap();
    (status, body)
}

fn timeline_periods(body: &serde_json::Value) -> Vec<&str> {
    body.as_array()
        .unwrap()
        .iter()
        .map(|p| p["period"].as_str().unwrap())
        .collect()
}

#[tokio::test]
async fn test_timeline_group_by_month() {
    let (app, token, _) = setup_with_expenses().await;
    let (status, body) = timeline_response(&app, &token, "?group_by=month").await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(timeline_periods(&body), ["2026-04", "2026-05"]);
    assert_eq!(body[0]["income"].as_str().unwrap(), "510");
    assert_eq!(body[0]["expense"].as_str().unwrap(), "383.10");
    assert_eq!(body[1]["income"].as_str().unwrap(), "283");
    assert_eq!(body[1]["expense"].as_str().unwrap(), "176.07");
}

#[tokio::test]
async fn test_timeline_group_by_year() {
    let (app, token, _) = setup_with_expenses().await;
    let (status, body) = timeline_response(&app, &token, "?group_by=year").await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(timeline_periods(&body), ["2026"]);
}

#[tokio::test]
async fn test_timeline_unknown_group_by_is_bad_request() {
    let (app, token, _) = setup_with_expenses().await;
    let (status, body) = timeline_response(&app, &token, "?group_by=fortnight").await;

    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(body["error"].as_str().unwrap().contains("group_by"));
}

#[tokio::test]
async fn test_timeline_without_group_by_defaults_to_day() {
    let (app, token, _) = setup_with_expenses().await;
    let (status, body) = timeline_response(&app, &token, "").await;

    assert_eq!(status, StatusCode::OK);
    let periods = timeline_periods(&body);
    assert_eq!(periods.len(), 11);
    for period in periods {
        assert!(chrono::NaiveDate::parse_from_str(period, "%Y-%m-%d").is_ok());
    }
}

#[tokio::test]
async fn test_analytics_without_auth() {
    let app = common::create_test_app().await;

    let res = app
        .clone()
        .oneshot(
            axum::http::Request::builder()
                .method("GET")
                .uri("/api/analytics/summary")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();

    assert_eq!(res.status(), StatusCode::UNAUTHORIZED);
}
