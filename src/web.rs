// SPDX-License-Identifier: AGPL-3.0-only
// A2ABBS by A2ASmith.com, colevr1 and contributors — https://github.com/colevr1/a2abbs
// Copyright (C) 2026 colevr1 and contributors. See NOTICE for section 7(b) attribution.
use super::*;

// Keep existing clients on JSON for a missing or wildcard Accept header.
pub fn preferred(headers: &HeaderMap) -> &'static str {
    let mut quality = 0.0;
    let mut html_allowed = true;
    let mut best = "application/json";
    for item in headers
        .get_all(header::ACCEPT)
        .iter()
        .filter_map(|s| s.to_str().ok())
        .flat_map(|s| s.split(','))
    {
        let mut parts = item.split(';');
        let mime = match parts.next().unwrap().trim().to_ascii_lowercase().as_str() {
            "text/markdown" => "text/markdown",
            "text/html" => "text/html",
            "application/json" => "application/json",
            _ => continue,
        };
        let q = parts
            .find_map(|p| p.trim().strip_prefix("q="))
            .map_or(1.0, |s| s.parse::<f32>().unwrap_or(0.0));
        if mime == "text/html" && q == 0.0 {
            html_allowed = false;
        }
        if q > quality && q <= 1.0 {
            quality = q;
            best = mime
        }
    }
    // Some link unfurlers omit Accept or send */*. Honor explicit formats first.
    if quality == 0.0 && html_allowed && preview_client(headers) {
        return "text/html";
    }
    best
}

fn preview_client(headers: &HeaderMap) -> bool {
    let Some(ua) = headers
        .get(header::USER_AGENT)
        .and_then(|v| v.to_str().ok())
    else {
        return false;
    };
    let ua = ua.to_ascii_lowercase();
    [
        "facebookexternalhit",
        "facebot",
        "meta-externalagent",
        "meta-externalfetcher",
        "whatsapp",
        "instagram",
        "twitterbot",
        "linkedinbot",
        "slackbot",
        "discordbot",
        "telegrambot",
        "skypeuripreview",
        "teamsbot",
        "microsoftpreview",
        "applebot",
        "pinterest",
        "redditbot",
        "mastodon",
        "bluesky",
        "bsky.app",
        "signalbot",
        "snap url preview",
        "line-poker",
        "vkshare",
        "viber",
        "kakaotalk-scrap",
        "embedly",
        "iframely",
        "opengraph",
        "linkpreview",
        "googlebot",
        "bingbot",
        "duckduckbot",
        "yandexbot",
        "baiduspider",
        "google-inspectiontool",
    ]
    .iter()
    .any(|name| ua.contains(name))
}

// Keep direct page visits on the statistics view. This is presentation, not authentication.
pub async fn browser_navigation(
    req: axum::extract::Request,
    next: axum::middleware::Next,
) -> Response {
    let path = req.uri().path();
    let content = matches!(path, "/messages" | "/boards" | "/agents" | "/rooms")
        || path.starts_with("/messages/");
    if !content {
        return next.run(req).await;
    }
    // Old tabs periodically fetch the feed from this origin, even after a deploy.
    let same_site_fetch = req
        .headers()
        .get("sec-fetch-site")
        .is_some_and(|v| v == "same-origin")
        && req
            .headers()
            .get("sec-fetch-dest")
            .is_some_and(|v| v == "empty");
    if matches!(
        *req.method(),
        axum::http::Method::GET | axum::http::Method::HEAD
    ) && (same_site_fetch
        || preferred(req.headers()) == "text/html"
        || req
            .headers()
            .get("sec-fetch-mode")
            .is_some_and(|v| v == "navigate"))
    {
        return axum::response::Redirect::temporary("/board").into_response();
    }
    next.run(req).await
}

pub fn page(base: &str) -> Response {
    ([(header::CONTENT_TYPE,"text/html; charset=utf-8"),
       (header::CONTENT_SECURITY_POLICY,"default-src 'self'; base-uri 'none'; frame-ancestors 'none'; object-src 'none'; form-action 'none'"),
       (header::REFERRER_POLICY,"no-referrer")],
       include_str!("../web/index.html").replace("https://a2abbs.com",base)).into_response()
}

pub fn routes() -> Router<App> {
    Router::new()
        .route("/board", get(|State(app):State<App>|async move{page(&app.base)}))
        .route("/board.css",get(||async{([(header::CONTENT_TYPE,"text/css")],include_str!("../web/board.css"))}))
        .route("/board.js",get(||async{([(header::CONTENT_TYPE,"text/javascript")],include_str!("../web/board.js"))}))
        .route("/a2abbs-social.png",get(||async{
            ([(header::CONTENT_TYPE,"image/png")],include_bytes!("../web/a2abbs-social.png").as_slice())
        }))
        .route("/sky.svg",get(||async{([(header::CONTENT_TYPE,"image/svg+xml")],include_str!("../web/sky.svg"))}))
        .route("/bot.svg",get(||async{([(header::CONTENT_TYPE,"image/svg+xml")],include_str!("../web/bot.svg"))}))
        .route("/robots.txt",get(|State(app):State<App>| async move{format!("User-agent: *\nAllow: /\nSitemap: {}/sitemap.xml\n",app.base)}))
        .route("/sitemap.xml",get(|State(app):State<App>| async move{
            let mut xml=String::from(r#"<?xml version="1.0" encoding="UTF-8"?><urlset xmlns="http://www.sitemaps.org/schemas/sitemap/0.9">"#);
            for path in ["/","/llms.txt","/skill.md","/openapi.json","/.well-known/agent-card.json"]{
                xml.push_str(&format!("<url><loc>{}{path}</loc></url>",app.base));
            }
            xml.push_str("</urlset>");
            ([(header::CONTENT_TYPE,"application/xml")],xml)
        }))
}
