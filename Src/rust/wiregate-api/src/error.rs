// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 NOXCIS

//! API error types and response helpers.

use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde_json::{json, Value};
use wiregate_types::ApiResponse;

#[derive(Debug, thiserror::Error)]
pub enum ApiError {
    #[error("{message}")]
    Http {
        status: StatusCode,
        message: String,
        data: Option<Value>,
    },
    #[error("{0}")]
    Internal(String),
}

impl ApiError {
    pub fn bad_request(message: impl Into<String>) -> Self {
        Self::Http {
            status: StatusCode::BAD_REQUEST,
            message: message.into(),
            data: None,
        }
    }

    pub fn unauthorized(message: impl Into<String>) -> Self {
        Self::Http {
            status: StatusCode::UNAUTHORIZED,
            message: message.into(),
            data: None,
        }
    }

    pub fn forbidden(message: impl Into<String>) -> Self {
        Self::Http {
            status: StatusCode::FORBIDDEN,
            message: message.into(),
            data: None,
        }
    }

    pub fn not_found(message: impl Into<String>) -> Self {
        Self::Http {
            status: StatusCode::NOT_FOUND,
            message: message.into(),
            data: None,
        }
    }

    pub fn unprocessable(message: impl Into<String>) -> Self {
        Self::Http {
            status: StatusCode::UNPROCESSABLE_ENTITY,
            message: message.into(),
            data: None,
        }
    }

    pub fn conflict(message: impl Into<String>) -> Self {
        Self::Http {
            status: StatusCode::CONFLICT,
            message: message.into(),
            data: None,
        }
    }

    pub fn with_data(mut self, value: Value) -> Self {
        if let Self::Http { data, .. } = &mut self {
            *data = Some(value);
        }
        self
    }

    pub fn internal(error: impl std::fmt::Display) -> Self {
        Self::Internal(error.to_string())
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let (status, message, data) = match self {
            Self::Http {
                status,
                message,
                data,
            } => (status, message, data),
            Self::Internal(message) => {
                tracing::error!(error = %message, "internal API error");
                (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "Internal server error".to_string(),
                    None,
                )
            }
        };
        let body = Json(json!({
            "status": false,
            "message": message,
            "data": data,
            "error": message,
        }));
        (status, body).into_response()
    }
}

impl From<wiregate_store::StoreError> for ApiError {
    fn from(error: wiregate_store::StoreError) -> Self {
        Self::internal(error)
    }
}

impl From<wiregate_domain::DomainError> for ApiError {
    fn from(error: wiregate_domain::DomainError) -> Self {
        Self::internal(error)
    }
}

impl From<wiregate_system::SystemError> for ApiError {
    fn from(error: wiregate_system::SystemError) -> Self {
        Self::internal(error)
    }
}

impl From<std::io::Error> for ApiError {
    fn from(error: std::io::Error) -> Self {
        Self::internal(error)
    }
}

impl From<serde_json::Error> for ApiError {
    fn from(error: serde_json::Error) -> Self {
        Self::internal(error)
    }
}

pub fn ok(data: Value) -> ApiResponse<Value> {
    ApiResponse::ok(data)
}

pub fn empty_ok() -> ApiResponse<Value> {
    ApiResponse::empty_ok()
}

pub fn ok_message(message: impl Into<String>, data: Value) -> ApiResponse<Value> {
    ApiResponse::ok_message(message, data)
}

pub fn fail(message: impl Into<String>) -> ApiResponse<Value> {
    ApiResponse::fail(message)
}

pub fn fail_data(message: impl Into<String>, data: Value) -> ApiResponse<Value> {
    let mut response = ApiResponse::fail(message);
    response.data = Some(data);
    response
}
