//! 网址规则：什么算网页，一个应用的 agent 能去哪些网站。

use url::Url;

/// 按浏览器的规则解析用户或 agent 写的网址；只接受 http 和 https。
pub fn parse_web_url(input: &str) -> Option<Url> {
    let text = input.trim().replace('\\', "/");
    let url = Url::parse(&if has_scheme(&text) { text } else { format!("https://{text}") }).ok()?;
    matches!(url.scheme(), "http" | "https").then_some(url)
}

/// “localhost:3000” 看起来像 scheme，按主机加端口处理。
fn has_scheme(text: &str) -> bool {
    let Some((head, tail)) = text.split_once(':') else { return false };
    let named = head.starts_with(|c: char| c.is_ascii_alphabetic())
        && head.chars().all(|c| c.is_ascii_alphanumeric() || "+.-".contains(c));
    let port = tail.split('/').next().unwrap_or_default();
    named && (port.is_empty() || !port.chars().all(|c| c.is_ascii_digit()))
}

pub fn host_of(url: &str) -> Option<String> {
    parse_web_url(url)?.host_str().map(str::to_string)
}

/// 一个应用的 agent 默认只能操作自己的主机（含子域名），其余主机要用户点头。
pub fn is_host_allowed(host: &str, app_url: &str, allowed: &[String]) -> bool {
    let Some(own) = host_of(app_url) else { return false };
    if host.is_empty() {
        return false;
    }
    if allowed.iter().any(|item| item == host) {
        return true;
    }
    let bare = |host: &str| host.strip_prefix("www.").unwrap_or(host).to_string();
    let base = bare(&own);
    bare(host) == base || host.ends_with(&format!(".{base}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn href(input: &str) -> Option<String> {
        parse_web_url(input).map(|url| url.to_string())
    }

    #[test]
    fn completes_addresses_people_type() {
        assert_eq!(href("mail.google.com").as_deref(), Some("https://mail.google.com/"));
        assert_eq!(href("localhost:3000/a").as_deref(), Some("https://localhost:3000/a"));
        assert_eq!(href(" http:\\\\a.test\\b ").as_deref(), Some("http://a.test/b"));
    }

    #[test]
    fn refuses_anything_but_web_pages() {
        for url in ["javascript:alert(1)", "file:///etc/passwd", "data:text/html,x", "chrome://settings", "about:blank", ""] {
            assert_eq!(href(url), None, "{url}");
        }
    }

    #[test]
    fn an_agent_keeps_to_its_own_site() {
        let app = "https://mail.google.com/";
        assert!(is_host_allowed("mail.google.com", app, &[]));
        assert!(is_host_allowed("app.notion.so", "https://www.notion.so/", &[]));
        for host in ["drive.google.com", "evilmail.google.com.attacker.test", "notmail.google.com", ""] {
            assert!(!is_host_allowed(host, app, &[]), "{host}");
        }
        assert!(is_host_allowed("drive.google.com", app, &["drive.google.com".into()]));
    }
}
