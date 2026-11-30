use axum::extract::{Query, State};
use axum::Json;

use crate::common::error::{AppError, AppResult};
use crate::common::models::dto::AnalyticsQuery;
use crate::common::services::analytics_service::{self, AmountKind, GroupBy};
use crate::common::services::usd_conversion;
use crate::common::services::expense_service;
use crate::common::state::AppState;
use crate::web::middleware::auth::AuthUser;

pub async fn summary(
    State(state): State<AppState>,
    auth: AuthUser,
    Query(query): Query<AnalyticsQuery>,
) -> AppResult<Json<serde_json::Value>> {
    usd_conversion::convert_to_usd(&state, auth.id).await.ok();
    let expenses =
        expense_service::get_user_expenses(&state, auth.id, query.from, query.to, query.description.as_deref()).await?;
    Ok(Json(serde_json::to_value(analytics_service::summary(&expenses, AmountKind::Usd)).unwrap()))
}

pub async fn by_category(
    State(state): State<AppState>,
    auth: AuthUser,
    Query(query): Query<AnalyticsQuery>,
) -> AppResult<Json<serde_json::Value>> {
    let expenses =
        expense_service::get_user_expenses(&state, auth.id, query.from, query.to, query.description.as_deref()).await?;
    Ok(Json(serde_json::to_value(analytics_service::by_category(&expenses, AmountKind::Native)).unwrap()))
}

pub async fn by_account(
    State(state): State<AppState>,
    auth: AuthUser,
    Query(query): Query<AnalyticsQuery>,
) -> AppResult<Json<serde_json::Value>> {
    let expenses =
        expense_service::get_user_expenses(&state, auth.id, query.from, query.to, query.description.as_deref()).await?;
    Ok(Json(serde_json::to_value(analytics_service::by_account(&expenses, AmountKind::Native)).unwrap()))
}

pub async fn timeline(
    State(state): State<AppState>,
    auth: AuthUser,
    Query(query): Query<AnalyticsQuery>,
) -> AppResult<Json<serde_json::Value>> {
    let expenses =
        expense_service::get_user_expenses(&state, auth.id, query.from, query.to, query.description.as_deref()).await?;
    let group_by = match query.group_by.as_deref() {
        None => GroupBy::Day,
        Some(raw) => GroupBy::parse(raw).ok_or_else(|| {
            AppError::BadRequest(format!(
                "invalid group_by '{raw}', expected day, week, month or year"
            ))
        })?,
    };
    Ok(Json(serde_json::to_value(analytics_service::timeline(&expenses, group_by, AmountKind::Native)).unwrap()))
}
