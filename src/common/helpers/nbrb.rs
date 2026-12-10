use chrono::NaiveDate;
use rust_decimal::Decimal;
use serde::Deserialize;

use super::http;
use crate::common::error::{AppError, AppResult};

#[derive(Debug, Clone, Copy)]
pub enum Currency {
    Usd,
    Eur,
}

impl Currency {
    fn as_str(&self) -> &'static str {
        match self {
            Currency::Usd => "USD",
            Currency::Eur => "EUR",
        }
    }
}

#[derive(Deserialize)]
struct RateResponse {
    #[serde(rename = "Cur_OfficialRate")]
    rate: Decimal,
}

const NBRB_API: &str = "https://api.nbrb.by";

fn rate_url(base_url: &str, currency: Currency, date: NaiveDate) -> String {
    format!(
        "{base_url}/exrates/rates/{}?parammode=2&ondate={}",
        currency.as_str(),
        date
    )
}

// check api https://www.nbrb.by/apihelp/exrates
pub async fn get_rate(currency: Currency, date: NaiveDate) -> AppResult<Decimal> {
    get_rate_from(http::client()?, NBRB_API, currency, date).await
}

async fn get_rate_from(
    client: &reqwest::Client,
    base_url: &str,
    currency: Currency,
    date: NaiveDate,
) -> AppResult<Decimal> {
    let url = rate_url(base_url, currency, date);

    let response = client
        .get(&url)
        .send()
        .await
        .map_err(|e| AppError::ExternalApi(e.to_string()))?;

    if !response.status().is_success() {
        return Err(AppError::ExternalApi(format!(
            "NBRB API returned status {} for {}",
            response.status(),
            url
        )));
    }

    let rate: RateResponse = response
        .json()
        .await
        .map_err(|e| AppError::ExternalApi(e.to_string()))?;

    Ok(rate.rate)
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::{StatusCode, header};
    use axum::{Router, routing::get};
    use rust_decimal::dec;
    use tokio::task::JoinHandle;

    // verbatim api.nbrb.by responses (2026-12-10): re-record from the API, never edit by hand
    const USD_BODY: &str = r#"{"Cur_ID":431,"Cur_Code":"840","Date":"2023-01-10T00:00:00","Cur_Abbreviation":"USD","Cur_Scale":1,"Cur_Name":"Доллар США","Cur_OfficialRate":2.7101}"#;
    const EUR_BODY: &str = r#"{"Cur_ID":451,"Cur_Code":"978","Date":"2023-08-21T00:00:00","Cur_Abbreviation":"EUR","Cur_Scale":1,"Cur_Name":"Евро","Cur_OfficialRate":3.4009}"#;
    const NOT_FOUND_BODY: &str = r#"{"type":"https://tools.ietf.org/html/rfc7231#section-6.5.4","title":"Not Found","status":404,"traceId":"|5d1b1050-4f38f9cbf93db73d."}"#;

    struct StubNbrb {
        client: reqwest::Client,
        base_url: String,
        task: JoinHandle<()>,
    }

    impl Drop for StubNbrb {
        fn drop(&mut self) {
            self.task.abort();
        }
    }

    // http_proxy or a system proxy would route the loopback stub through the proxy
    fn direct_client() -> reqwest::Client {
        reqwest::Client::builder().no_proxy().build().unwrap()
    }

    // loopback is reachable because get_rate talks to the client directly,
    // not through the SSRF-guarded fetch_bytes
    async fn stub_nbrb(status: StatusCode, body: &'static str) -> StubNbrb {
        let app = Router::new().route(
            "/exrates/rates/{currency}",
            get(
                move || async move { (status, [(header::CONTENT_TYPE, "application/json")], body) },
            ),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base_url = format!("http://{}", listener.local_addr().unwrap());
        let task = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        StubNbrb {
            client: direct_client(),
            base_url,
            task,
        }
    }

    fn date(year: i32, month: u32, day: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(year, month, day).unwrap()
    }

    #[test]
    fn url_carries_abbreviation_and_iso_date() {
        assert_eq!(
            rate_url(NBRB_API, Currency::Usd, date(2023, 1, 10)),
            "https://api.nbrb.by/exrates/rates/USD?parammode=2&ondate=2023-01-10"
        );
    }

    #[tokio::test]
    async fn parses_rate_from_response() {
        for (currency, day, body, expected) in [
            (Currency::Usd, date(2023, 1, 10), USD_BODY, dec!(2.7101)),
            (Currency::Eur, date(2023, 8, 21), EUR_BODY, dec!(3.4009)),
        ] {
            let stub = stub_nbrb(StatusCode::OK, body).await;
            let rate = get_rate_from(&stub.client, &stub.base_url, currency, day)
                .await
                .unwrap();
            assert_eq!(rate, expected, "{currency:?} on {day}");
        }
    }

    #[tokio::test]
    async fn non_success_status_is_external_api_error() {
        let stub = stub_nbrb(StatusCode::NOT_FOUND, NOT_FOUND_BODY).await;
        let err = get_rate_from(
            &stub.client,
            &stub.base_url,
            Currency::Usd,
            date(2030, 1, 1),
        )
        .await
        .unwrap_err();
        assert!(
            matches!(err, AppError::ExternalApi(ref msg) if msg.contains("404")),
            "{err:?}"
        );
    }

    #[tokio::test]
    async fn malformed_body_is_external_api_error() {
        let stub = stub_nbrb(StatusCode::OK, "not json").await;
        let err = get_rate_from(
            &stub.client,
            &stub.base_url,
            Currency::Usd,
            date(2023, 1, 10),
        )
        .await
        .unwrap_err();
        assert!(matches!(err, AppError::ExternalApi(_)), "{err:?}");
    }

    #[tokio::test]
    async fn unsent_request_is_external_api_error() {
        // a base URL without a host fails inside send() — the line that also maps transport
        // errors — without racing on a closed port
        let client = direct_client();
        let err = get_rate_from(&client, "", Currency::Usd, date(2023, 1, 10))
            .await
            .unwrap_err();
        assert!(matches!(err, AppError::ExternalApi(_)), "{err:?}");
    }

    #[tokio::test]
    #[ignore = "hits the real api.nbrb.by"]
    async fn usd_rate_on_fixed_date() {
        let rate = get_rate(Currency::Usd, NaiveDate::from_ymd_opt(2023, 1, 10).unwrap())
            .await
            .unwrap();
        assert_eq!(rate.round_dp(4), dec!(2.7101));
    }

    #[tokio::test]
    #[ignore = "hits the real api.nbrb.by"]
    async fn eur_rate_on_fixed_date() {
        let rate = get_rate(Currency::Eur, NaiveDate::from_ymd_opt(2023, 8, 21).unwrap())
            .await
            .unwrap();
        assert_eq!(rate.round_dp(4), dec!(3.4009));
    }

    #[tokio::test]
    #[ignore = "hits the real api.nbrb.by"]
    async fn future_date_returns_error() {
        let future = chrono::Utc::now().date_naive() + chrono::TimeDelta::days(365);
        let result = get_rate(Currency::Usd, future).await;
        assert!(matches!(result, Err(AppError::ExternalApi(_))));
    }
}
