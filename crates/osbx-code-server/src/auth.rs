//! Authentication, token hashing, and Axum extractors for web principals and sandbox agents.

use axum::extract::FromRequestParts;
use axum::http::header::AUTHORIZATION;
use axum::http::request::Parts;
use chrono::{DateTime, Utc};
use rand::RngCore;
use sha2::{Digest, Sha256};
use sqlx::Row;
use subtle::ConstantTimeEq;
use uuid::Uuid;

use osbx_code_proto::{AuthMode, Principal, PrincipalRole};

use crate::error::AppError;
use crate::state::AppState;

/// Default local admin user seeded by `migrations/0001_init.sql`.
pub const DEFAULT_LOCAL_ADMIN_ID: Uuid = Uuid::from_u128(1);

/// Compute lowercase hex SHA-256 digest of a plaintext bearer/enrollment token.
pub fn hash_token(token: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(token.as_bytes());
    hex::encode(hasher.finalize())
}

/// Constant-time string comparison for static token verification.
pub fn constant_time_eq(a: &str, b: &str) -> bool {
    let a_bytes = a.as_bytes();
    let b_bytes = b.as_bytes();
    if a_bytes.len() != b_bytes.len() {
        return false;
    }
    bool::from(a_bytes.ct_eq(b_bytes))
}

/// Generate a high-entropy prefixed token (e.g. `osbx_enr_...` or `osbx_sbx_...`)
/// returning `(plaintext, prefix, sha256_hash)`.
pub fn generate_token(kind_prefix: &str) -> (String, String, String) {
    let mut bytes = [0u8; 32];
    rand::rng().fill_bytes(&mut bytes);
    let random_hex = hex::encode(bytes);
    let plaintext = format!("{kind_prefix}_{random_hex}");
    let prefix = plaintext.chars().take(16).collect::<String>();
    let token_hash = hash_token(&plaintext);
    (plaintext, prefix, token_hash)
}

/// Extract a bearer token from `Authorization: Bearer <token>` or `?token=<token>` query param
/// (the query fallback supports browser WebSocket upgrades where custom headers are unavailable).
pub fn extract_bearer_token(parts: &Parts) -> Option<String> {
    if let Some(header_val) = parts.headers.get(AUTHORIZATION)
        && let Ok(raw) = header_val.to_str()
    {
        let trimmed = raw.trim();
        if let Some(token) = trimmed
            .strip_prefix("Bearer ")
            .or_else(|| trimmed.strip_prefix("bearer "))
        {
            let token = token.trim();
            if !token.is_empty() {
                return Some(token.to_owned());
            }
        }
    }

    if let Some(query) = parts.uri.query() {
        for pair in query.split('&') {
            if let Some((k, v)) = pair.split_once('=')
                && (k == "token" || k == "access_token")
                && !v.is_empty()
            {
                return Some(v.to_owned());
            }
        }
    }

    None
}

/// Normalized authenticated user principal for web UI & REST API routes.
#[derive(Debug, Clone)]
pub struct AuthPrincipal(pub Principal);

impl AuthPrincipal {
    pub fn local_admin() -> Principal {
        Principal {
            id: DEFAULT_LOCAL_ADMIN_ID,
            username: "local-admin".to_owned(),
            display_name: "Local Admin".to_owned(),
            email: None,
            role: PrincipalRole::Admin,
            created_at: DateTime::<Utc>::from_timestamp(0, 0).unwrap_or_else(Utc::now),
        }
    }
}

impl FromRequestParts<AppState> for AuthPrincipal {
    type Rejection = AppError;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &AppState,
    ) -> Result<Self, Self::Rejection> {
        match state.config.auth_mode {
            AuthMode::Local => {
                // Attempt to fetch the seeded local admin row so timestamps/display name stay accurate,
                // falling back cleanly to the canonical local-admin principal if needed.
                let principal = fetch_user_by_id(&state.db, DEFAULT_LOCAL_ADMIN_ID)
                    .await
                    .ok()
                    .flatten()
                    .unwrap_or_else(Self::local_admin);
                Ok(Self(principal))
            }
            AuthMode::Token => {
                let token = extract_bearer_token(parts)
                    .ok_or_else(|| AppError::unauthorized("missing bearer token"))?;

                // 1. Check static configured OSBX_CODE_AUTH_TOKEN first.
                if let Some(expected) = state.config.auth_token.as_deref()
                    && constant_time_eq(&token, expected)
                {
                    let principal = fetch_user_by_id(&state.db, DEFAULT_LOCAL_ADMIN_ID)
                        .await
                        .ok()
                        .flatten()
                        .unwrap_or_else(Self::local_admin);
                    return Ok(Self(principal));
                }

                // 2. Check hashed `auth_tokens` table.
                let token_hash = hash_token(&token);
                let row = sqlx::query(
                    r#"
                    SELECT t.id AS token_id, u.id, u.username, u.display_name, u.email, u.role, u.created_at
                    FROM auth_tokens t
                    JOIN users u ON u.id = t.user_id
                    WHERE t.token_hash = $1
                      AND t.revoked_at IS NULL
                      AND (t.expires_at IS NULL OR t.expires_at > now())
                      AND u.is_active = TRUE
                    "#,
                )
                .bind(&token_hash)
                .fetch_optional(&state.db)
                .await?;

                let Some(row) = row else {
                    return Err(AppError::unauthorized("invalid or expired bearer token"));
                };

                let token_id: Uuid = row.try_get("token_id")?;
                let _ = sqlx::query("UPDATE auth_tokens SET last_used_at = now() WHERE id = $1")
                    .bind(token_id)
                    .execute(&state.db)
                    .await;

                let principal = principal_from_row(&row)?;
                Ok(Self(principal))
            }
            AuthMode::Oidc => {
                // Clean integration hook for future `osbx-control` OIDC/JWT gateway validation.
                // Expects trusted proxy/gateway headers or verified JWT mapped to `users.external_subject`.
                if let Some(subject) = parts
                    .headers
                    .get("x-osbx-subject")
                    .and_then(|v| v.to_str().ok())
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    let row = sqlx::query(
                        r#"
                        SELECT id, username, display_name, email, role, created_at
                        FROM users
                        WHERE external_subject = $1 AND is_active = TRUE
                        "#,
                    )
                    .bind(subject)
                    .fetch_optional(&state.db)
                    .await?;

                    if let Some(row) = row {
                        return Ok(Self(principal_from_row(&row)?));
                    }
                }
                Err(AppError::unauthorized(
                    "OIDC authentication required (no verified subject found)",
                ))
            }
        }
    }
}

/// Authenticated sandbox agent identity extracted from `Authorization: Bearer <sandbox_token>`.
#[derive(Debug, Clone)]
pub struct SandboxAuth {
    pub sandbox_id: Uuid,
    pub owner_user_id: Uuid,
    pub project_id: Option<Uuid>,
    pub name: String,
    pub workspace_path: String,
}

impl FromRequestParts<AppState> for SandboxAuth {
    type Rejection = AppError;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &AppState,
    ) -> Result<Self, Self::Rejection> {
        let token = extract_bearer_token(parts)
            .ok_or_else(|| AppError::unauthorized("missing sandbox bearer token"))?;
        let token_hash = hash_token(&token);

        let row = sqlx::query(
            r#"
            SELECT id, owner_user_id, project_id, name, workspace_path
            FROM sandboxes
            WHERE token_hash = $1
              AND revoked_at IS NULL
              AND status <> 'revoked'
            "#,
        )
        .bind(&token_hash)
        .fetch_optional(&state.db)
        .await?;

        let Some(row) = row else {
            return Err(AppError::unauthorized("invalid or revoked sandbox token"));
        };

        Ok(Self {
            sandbox_id: row.try_get("id")?,
            owner_user_id: row.try_get("owner_user_id")?,
            project_id: row.try_get("project_id")?,
            name: row.try_get("name")?,
            workspace_path: row.try_get("workspace_path")?,
        })
    }
}

async fn fetch_user_by_id(pool: &sqlx::PgPool, user_id: Uuid) -> sqlx::Result<Option<Principal>> {
    let row = sqlx::query(
        "SELECT id, username, display_name, email, role, created_at FROM users WHERE id = $1 AND is_active = TRUE",
    )
    .bind(user_id)
    .fetch_optional(pool)
    .await?;

    match row {
        Some(row) => Ok(Some(principal_from_row(&row)?)),
        None => Ok(None),
    }
}

fn principal_from_row(row: &sqlx::postgres::PgRow) -> sqlx::Result<Principal> {
    let role_str: String = row.try_get("role")?;
    let role = match role_str.as_str() {
        "admin" => PrincipalRole::Admin,
        "viewer" => PrincipalRole::Viewer,
        _ => PrincipalRole::Member,
    };
    Ok(Principal {
        id: row.try_get("id")?,
        username: row.try_get("username")?,
        display_name: row.try_get("display_name")?,
        email: row.try_get("email")?,
        role,
        created_at: row.try_get("created_at")?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn token_hashing_and_generation() {
        let (plaintext, prefix, digest) = generate_token("osbx_enr");
        assert!(plaintext.starts_with("osbx_enr_"));
        assert_eq!(prefix.len(), 16);
        assert_eq!(digest, hash_token(&plaintext));
        assert_eq!(digest.len(), 64);
    }

    #[test]
    fn constant_time_compare() {
        assert!(constant_time_eq("secret-token-123", "secret-token-123"));
        assert!(!constant_time_eq("secret-token-123", "secret-token-124"));
        assert!(!constant_time_eq("short", "longer-token"));
    }
}
