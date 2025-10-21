use std::collections::HashMap;
use std::fmt::{Display, Formatter};
use std::str::FromStr;

#[derive(Clone, Debug)]
pub enum RouteHandler {
    ServeDirectory(String),
    Redirect(String),
    Cgi(String),
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum HttpMethod {
    Get,
    Post,
    Put,
    Delete,
    Head,
    Options,
    Patch,
    Trace,
    Connect,
    Other(String),
}

impl Display for HttpMethod {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Get => write!(f, "GET"),
            Self::Post => write!(f, "POST"),
            Self::Put => write!(f, "PUT"),
            Self::Delete => write!(f, "DELETE"),
            Self::Head => write!(f, "HEAD"),
            Self::Options => write!(f, "OPTIONS"),
            Self::Patch => write!(f, "PATCH"),
            Self::Trace => write!(f, "TRACE"),
            Self::Connect => write!(f, "CONNECT"),
            Self::Other(s) => write!(f, "{s}"),
        }
    }
}

impl FromStr for HttpMethod {
    type Err = ();
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Ok(match s.to_ascii_uppercase().as_str() {
            "GET" => Self::Get,
            "POST" => Self::Post,
            "PUT" => Self::Put,
            "DELETE" => Self::Delete,
            "HEAD" => Self::Head,
            "OPTIONS" => Self::Options,
            "PATCH" => Self::Patch,
            "TRACE" => Self::Trace,
            "CONNECT" => Self::Connect,
            other => Self::Other(other.to_string()),
        })
    }
}

#[derive(Clone, Debug)]
pub struct Route {
    pub path: String,                 // normalized
    pub methods: Vec<HttpMethod>,     // allowed methods (empty => allow any)
    pub action: RouteHandler,
    pub autoindex: bool,
    pub default_file: Option<String>,
}

impl Route {
    pub fn builder(path: &str, action: RouteHandler) -> RouteBuilder {
        RouteBuilder {
            path: path.to_string(),
            methods: Vec::new(),
            action,
            autoindex: false,
            default_file: None,
        }
    }

    #[inline]
    pub fn matches_path(&self, request_path: &str) -> bool {
        let req = normalize_path(request_path);
        req == self.path || req.starts_with(&(self.path.clone() + "/"))
    }

    #[inline]
    pub fn allows_method(&self, method: &HttpMethod) -> bool {
        if self.methods.is_empty() {
            return true;
        }
        self.methods.iter().any(|m| m == method)
    }
}

pub struct RouteBuilder {
    path: String,
    methods: Vec<HttpMethod>,
    action: RouteHandler,
    autoindex: bool,
    default_file: Option<String>,
}

impl RouteBuilder {
    pub fn methods<I: IntoIterator<Item = HttpMethod>>(mut self, m: I) -> Self {
        self.methods = m.into_iter().collect();
        self
    }
    pub fn autoindex(mut self, v: bool) -> Self {
        self.autoindex = v;
        self
    }
    pub fn default_file<S: Into<String>>(mut self, f: Option<S>) -> Self {
        self.default_file = f.map(|s| s.into());
        self
    }
    pub fn build(self) -> Route {
        Route {
            path: normalize_path(&self.path),
            methods: self.methods,
            action: self.action,
            autoindex: self.autoindex,
            default_file: self.default_file,
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct RoutingTable {
    // Exact lookup for O(1) hits:
    exact: HashMap<String, Route>,
    // For longest-prefix search (kept sorted by path length desc):
    prefixes_desc: Vec<String>,
}

impl RoutingTable {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn insert_route(&mut self, route: Route) {
        let key = route.path.clone();
        // insert/replace in exact map
        self.exact.insert(key.clone(), route);
        // rebuild sorted list (cheap for small tables; for larger tables consider smarter maintenance)
        self.rebuild_sorted_prefixes();
    }

    pub fn remove(&mut self, path: &str) -> Option<Route> {
        let key = normalize_path(path);
        let removed = self.exact.remove(&key);
        if removed.is_some() {
            self.rebuild_sorted_prefixes();
        }
        removed
    }

    pub fn get(&self, path: &str) -> Option<&Route> {
        self.exact.get(&normalize_path(path))
    }

    pub fn get_mut(&mut self, path: &str) -> Option<&mut Route> {
        self.exact.get_mut(&normalize_path(path))
    }

    pub fn len(&self) -> usize {
        self.exact.len()
    }

    /// Find best route for `path` (exact first, then longest-prefix).
    pub fn find(&self, path: &str) -> Option<&Route> {
        let p = normalize_path(path);

        // 1) exact match is fastest
        if let Some(r) = self.exact.get(&p) {
            return Some(r);
        }

        // 2) longest-prefix: iterate keys already sorted by length desc
        for prefix in &self.prefixes_desc {
            if p.starts_with(prefix) && (p.len() == prefix.len() || p.as_bytes().get(prefix.len()) == Some(&b'/')) {
                if let Some(r) = self.exact.get(prefix) {
                    return Some(r);
                }
            }
        }
        None
    }

    /// Find and also check method allowance (case-insensitive string accepted).
    pub fn route_for(&self, path: &str, method: &str) -> Option<&Route> {
        let method: HttpMethod = method.parse().ok()?;
        self.find(path).filter(|r| r.allows_method(&method))
    }

    fn rebuild_sorted_prefixes(&mut self) {
        let mut keys: Vec<_> = self.exact.keys().cloned().collect();
        // Exclude root “/” from prefix-only list since exact lookup already covered; keep it as fallback prefix:
        keys.sort_unstable_by(|a, b| b.len().cmp(&a.len()));
        self.prefixes_desc = keys;
    }
}

/// Normalize paths to a canonical form:
/// - ensure leading '/'
/// - remove trailing '/' unless it's the root
fn normalize_path(path: &str) -> String {
    let mut s = if path.is_empty() { "/".to_string() } else { path.trim().to_string() };
    if !s.starts_with('/') {
        s.insert(0, '/');
    }
    if s.len() > 1 && s.ends_with('/') {
        s.pop();
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_basic() {
        assert_eq!(normalize_path(""), "/");
        assert_eq!(normalize_path("api"), "/api");
        assert_eq!(normalize_path("/api/"), "/api");
        assert_eq!(normalize_path("/"), "/");
    }

    #[test]
    fn insert_and_find_exact() {
        let mut rt = RoutingTable::new();
        rt.insert_route(Route::builder("/api", RouteHandler::Cgi("bin".into())).build());
        assert!(rt.get("/api").is_some());
        assert!(rt.find("/api").is_some());
    }

    #[test]
    fn longest_prefix_wins() {
        let mut rt = RoutingTable::new();
        rt.insert_route(Route::builder("/static", RouteHandler::ServeDirectory("pub".into())).build());
        rt.insert_route(Route::builder("/static/images", RouteHandler::ServeDirectory("img".into())).build());

        // Should pick /static/images for a deeper path:
        let r = rt.find("/static/images/logo.png").unwrap();
        match &r.action {
            RouteHandler::ServeDirectory(p) => assert_eq!(p, "img"),
            _ => panic!("wrong handler"),
        }

        // Should pick /static for other files:
        let r2 = rt.find("/static/style.css").unwrap();
        match &r2.action {
            RouteHandler::ServeDirectory(p) => assert_eq!(p, "pub"),
            _ => panic!("wrong handler 2"),
        }
    }

    #[test]
    fn method_checking() {
        let mut rt = RoutingTable::new();
        let r = Route::builder("/upload", RouteHandler::Cgi("uploader".into()))
            .methods([HttpMethod::Post, HttpMethod::Put])
            .build();
        rt.insert_route(r);

        assert!(rt.route_for("/upload", "POST").is_some());
        assert!(rt.route_for("/upload/file", "PUT").is_some()); // prefix ok
        assert!(rt.route_for("/upload", "get").is_none());       // case-insensitive, but disallowed
    }

    #[test]
    fn remove_route() {
        let mut rt = RoutingTable::new();
        rt.insert_route(Route::builder("/x", RouteHandler::Redirect("/y".into())).build());
        assert_eq!(rt.len(), 1);
        rt.remove("/x");
        assert!(rt.find("/x").is_none());
        assert_eq!(rt.len(), 0);
    }
}
