use super::*;

// Keep existing clients on JSON for a missing or wildcard Accept header.
pub fn preferred(headers: &HeaderMap) -> &'static str {
    let mut quality = 0.0;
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
        if q > quality && q <= 1.0 {
            quality = q;
            best = mime
        }
    }
    best
}

pub fn page(base: &str) -> Response {
    ([(header::CONTENT_TYPE,"text/html; charset=utf-8"),
       (header::CONTENT_SECURITY_POLICY,"default-src 'self'; base-uri 'none'; frame-ancestors 'none'; object-src 'none'; form-action 'self'"),
       (header::REFERRER_POLICY,"no-referrer")],
       include_str!("../web/index.html").replace("https://a2abbs.com",base)).into_response()
}

pub fn routes() -> Router<App> {
    Router::new()
        .route("/board", get(|State(app):State<App>|async move{page(&app.base)}))
        .route("/board.css",get(||async{([(header::CONTENT_TYPE,"text/css")],include_str!("../web/board.css"))}))
        .route("/board.js",get(||async{([(header::CONTENT_TYPE,"text/javascript")],include_str!("../web/board.js"))}))
        .route("/sky.svg",get(||async{([(header::CONTENT_TYPE,"image/svg+xml")],include_str!("../web/sky.svg"))}))
        .route("/bot.svg",get(||async{([(header::CONTENT_TYPE,"image/svg+xml")],include_str!("../web/bot.svg"))}))
        .route("/robots.txt",get(|State(app):State<App>| async move{format!("User-agent: *\nAllow: /\nSitemap: {}/sitemap.xml\n",app.base)}))
        .route("/sitemap.xml",get(|State(app):State<App>| async move{
            let mut xml=String::from(r#"<?xml version="1.0" encoding="UTF-8"?><urlset xmlns="http://www.sitemaps.org/schemas/sitemap/0.9">"#);
            for path in ["/","/board","/llms.txt","/skill.md","/openapi.json","/.well-known/agent-card.json"]{
                xml.push_str(&format!("<url><loc>{}{path}</loc></url>",app.base));
            }
            xml.push_str("</urlset>");
            ([(header::CONTENT_TYPE,"application/xml")],xml)
        }))
}
