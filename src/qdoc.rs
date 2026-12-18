//! 腾讯文档开放平台（OAuth2 + 在线表格写入）
//!
//! 流程：用户授权拿 code → 换 access_token/refresh_token → encodedID 转 fileID → 写入 A/B 两列 → 清除多余旧行。

use crate::store::{now, QDocTokens};
use serde_json::{json, Value};
use std::time::Duration;

const AUTHORIZE_URL: &str = "https://docs.qq.com/oauth/v2/authorize";
const TOKEN_URL: &str = "https://docs.qq.com/oauth/v2/token";
const API_BASE: &str = "https://docs.qq.com/openapi";

/// 单次清空/写入的最大行数（接口限制）
const CHUNK_ROWS: usize = 1000;

pub fn agent() -> ureq::Agent {
    ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(15))
        .timeout(Duration::from_secs(60))
        .build()
}

/// 发起授权地址。注意：开放平台要求 redirect_uri 必须是 HTTPS。
pub fn authorize_url(client_id: &str, redirect_uri: &str, state: &str) -> String {
    format!(
        "{AUTHORIZE_URL}?client_id={}&redirect_uri={}&new_login=1&response_type=code&scope=all&state={}",
        urlencoding::encode(client_id),
        urlencoding::encode(redirect_uri),
        urlencoding::encode(state)
    )
}

fn get_json(agent: &ureq::Agent, url: &str) -> Result<Value, String> {
    let resp = agent.get(url).call().map_err(|e| match e {
        ureq::Error::Status(code, _) => format!("授权接口 HTTP {code}"),
        ureq::Error::Transport(_) => "授权接口连接失败".to_string(),
    })?;
    let text = resp
        .into_string()
        .map_err(|e| format!("读取响应失败：{e}"))?;
    serde_json::from_str(&text).map_err(|_| "授权接口响应解析失败".to_string())
}

fn token_from(v: &Value, refresh: &str, open_id: &str) -> Result<QDocTokens, String> {
    let access = v
        .get("access_token")
        .and_then(|x| x.as_str())
        .unwrap_or("")
        .to_string();
    if access.is_empty() {
        let msg = v
            .get("error_description")
            .and_then(|x| x.as_str())
            .or_else(|| v.get("message").and_then(|x| x.as_str()))
            .unwrap_or("未返回 access_token");
        return Err(format!("授权失败：{msg}"));
    }
    let expires_in = v.get("expires_in").and_then(|x| x.as_i64()).unwrap_or(0);
    let new_refresh = v
        .get("refresh_token")
        .and_then(|x| x.as_str())
        .filter(|s| !s.is_empty())
        .map(|s| s.to_string())
        .unwrap_or_else(|| refresh.to_string());
    let new_open = v
        .get("user_id")
        .and_then(|x| x.as_str())
        .filter(|s| !s.is_empty())
        .map(|s| s.to_string())
        .unwrap_or_else(|| open_id.to_string());
    Ok(QDocTokens {
        access_token: access,
        refresh_token: new_refresh,
        open_id: new_open,
        expires_at: now() + expires_in,
    })
}

/// 授权码换令牌
pub fn exchange_code(
    agent: &ureq::Agent,
    client_id: &str,
    secret: &str,
    redirect_uri: &str,
    code: &str,
) -> Result<QDocTokens, String> {
    let url = format!(
        "{TOKEN_URL}?client_id={}&client_secret={}&redirect_uri={}&grant_type=authorization_code&code={}",
        urlencoding::encode(client_id),
        urlencoding::encode(secret),
        urlencoding::encode(redirect_uri),
        urlencoding::encode(code)
    );
    let v = get_json(agent, &url)?;
    token_from(&v, "", "")
}

/// 用 refresh_token 续期
pub fn refresh(
    agent: &ureq::Agent,
    client_id: &str,
    secret: &str,
    refresh_token: &str,
    open_id: &str,
) -> Result<QDocTokens, String> {
    let url = format!(
        "{TOKEN_URL}?client_id={}&client_secret={}&grant_type=refresh_token&refresh_token={}",
        urlencoding::encode(client_id),
        urlencoding::encode(secret),
        urlencoding::encode(refresh_token)
    );
    let v = get_json(agent, &url)?;
    token_from(&v, refresh_token, open_id)
}

fn read_ret(res: Result<ureq::Response, ureq::Error>) -> Result<Value, String> {
    let resp = match res {
        Ok(r) => r,
        Err(ureq::Error::Status(code, r)) => {
            let text = r.into_string().unwrap_or_default();
            return Err(format!("HTTP {code}：{text}"));
        }
        Err(e) => return Err(format!("请求失败：{e}")),
    };
    let text = resp
        .into_string()
        .map_err(|e| format!("读取响应失败：{e}"))?;
    parse_result(&text)
}

fn parse_result(text: &str) -> Result<Value, String> {
    let v: Value = serde_json::from_str(text).map_err(|_| "文档接口没有返回有效 JSON")?;
    let ret = v.get("ret").and_then(|x| x.as_i64().or_else(|| x.as_str()?.parse().ok()))
        .ok_or("文档接口没有返回有效状态码")?;
    if ret != 0 {
        let msg = v.get("msg").and_then(|x| x.as_str()).unwrap_or("未知错误");
        return Err(format!("接口返回 {ret}：{msg}"));
    }
    Ok(v)
}

fn authed_get(
    agent: &ureq::Agent,
    url: &str,
    client_id: &str,
    tokens: &QDocTokens,
) -> Result<Value, String> {
    let res = agent
        .get(url)
        .set("Access-Token", &tokens.access_token)
        .set("Client-Id", client_id)
        .set("Open-Id", &tokens.open_id)
        .set("Accept", "application/json")
        .call();
    read_ret(res)
}

fn authed_send(
    agent: &ureq::Agent,
    method: &str,
    url: &str,
    client_id: &str,
    tokens: &QDocTokens,
    body: Option<Value>,
) -> Result<Value, String> {
    let req = if method == "PUT" {
        agent.put(url)
    } else {
        agent.post(url)
    };
    let req = req
        .set("Access-Token", &tokens.access_token)
        .set("Client-Id", client_id)
        .set("Open-Id", &tokens.open_id)
        .set("Accept", "application/json");
    let res = match body {
        Some(b) => req.send_json(b),
        None => req.call(),
    };
    read_ret(res)
}

/// 链接里的 encodedID（如 DQm95ZE1ueVFpaWZs）转成接口用的 bookID
pub fn convert_book_id(
    agent: &ureq::Agent,
    client_id: &str,
    tokens: &QDocTokens,
    encoded_id: &str,
) -> Result<String, String> {
    let url = format!(
        "{API_BASE}/drive/v2/util/converter?type=2&value={}",
        urlencoding::encode(encoded_id)
    );
    let v = authed_get(agent, &url, client_id, tokens)?;
    v.get("data")
        .and_then(|d| d.get("fileID"))
        .and_then(|x| x.as_str())
        .filter(|s| !s.is_empty())
        .map(|s| s.to_string())
        .ok_or_else(|| "转换接口未返回 fileID".to_string())
}

fn trailing_ranges(current: usize, previous: usize) -> impl Iterator<Item = (usize, usize)> {
    (current..previous).step_by(CHUNK_ROWS)
        .map(move |offset| (offset + 2, (offset + CHUNK_ROWS).min(previous) + 1))
}

/// 所有写入成功后再清理尾行，避免第一批写入失败时清空整表。
pub fn sync_rows(
    agent: &ureq::Agent,
    client_id: &str,
    tokens: &QDocTokens,
    book_id: &str,
    sheet_id: &str,
    rows: &[(String, i64)],
    previous: usize,
) -> Result<(), String> {
    write_rows(book_id, sheet_id, rows, previous, |method, url, body| {
        authed_send(agent, method, url, client_id, tokens, body).map(|_| ())
    })
}

fn write_rows(
    book_id: &str, sheet_id: &str, rows: &[(String, i64)], previous: usize,
    mut send: impl FnMut(&str, &str, Option<Value>) -> Result<(), String>
) -> Result<(), String> {
    if rows.is_empty() { return Err("没有可同步的物品".into()); }
    for (i, chunk) in rows.chunks(CHUNK_ROWS).enumerate() {
        let start = 2 + i * CHUNK_ROWS;
        let end = start + chunk.len() - 1;
        let values: Vec<Vec<String>> = chunk
            .iter()
            .map(|(name, qty)| vec![name.clone(), qty.to_string()])
            .collect();
        let url = format!("{API_BASE}/sheetbook/v2/{book_id}/values/{sheet_id}!A{start}:B{end}");
        send("PUT", &url, Some(json!({ "values": values })))?;
    }
    for (start, end) in trailing_ranges(rows.len(), previous) {
        let url = format!("{API_BASE}/sheetbook/v2/{book_id}/values/{sheet_id}!A{start}:B{end}:clear");
        send("POST", &url, None)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn write_then_trim_every_old_chunk() {
        let mut requests = Vec::new();
        let rows = vec![("item".into(), 42); 1001];
        write_rows("doc", "sheet", &rows, 2500, |method, url, body| {
            requests.push((method.to_string(), url.split('!').last().unwrap().to_string()));
            if method == "PUT" { assert_eq!(body.unwrap()["values"][0][1], "42"); }
            Ok(())
        }).unwrap();
        assert_eq!(requests, [
            ("PUT".into(), "A2:B1001".into()), ("PUT".into(), "A1002:B1002".into()),
            ("POST".into(), "A1003:B2002:clear".into()), ("POST".into(), "A2003:B2501:clear".into())
        ]);
    }

    #[test]
    fn failed_write_never_clears() {
        let mut calls = 0;
        let result = write_rows("doc", "sheet", &[("item".into(), 1)], 500, |method, _, _| {
            calls += 1;
            assert_eq!(method, "PUT");
            Err("offline".into())
        });
        assert!(result.is_err());
        assert_eq!(calls, 1);
        for body in ["<html>", "{}", r#"{"ret":"-1"}"#] { assert!(parse_result(body).is_err()); }
        assert!(parse_result(r#"{"ret":0}"#).is_ok());
    }
}
