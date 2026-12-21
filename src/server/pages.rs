//! The page routes and the static files of the web UI: the web shell
//! (`web/`, `REVIEWER_WEB_DIR`) and the web folder of each module that is on
//! (`<modules dir>/<id>/ui/web/`, served at `/js/modules/<id>/`).

use axum::routing::get_service;
use std::path::{Path, PathBuf};
use tower_http::services::{ServeDir, ServeFile};

/// The web UI: `index.html` for the page paths of the modules that are on
/// (`pages`: `/reviews`, `/reviews/{*rest}`), so a reload or a shared link opens the
/// same view; every other path is a file of `web_dir`. Mounted after
/// `/api`, so it never answers an API path.
///
/// `module_webs`: each module that is on, with its web folder, served at
/// `/js/modules/<id>/` (so its files import the shell's as
/// `../../shell/...`, as they always did). A module that is off has no such
/// path: its files answer 404 like any missing file.
pub fn app_routes(web_dir: &Path, pages: &[&str], module_webs: &[(&str, PathBuf)]) -> axum::Router {
    let index = web_dir.join("index.html");
    let mut router = axum::Router::new();
    for page in pages {
        router = router.route(page, get_service(ServeFile::new(&index)));
    }
    for (id, dir) in module_webs {
        router = router.nest_service(&format!("/js/modules/{id}"), ServeDir::new(dir));
    }
    router.fallback_service(ServeDir::new(web_dir))
}

/// A module's web folder for the web platform, under the folder that holds
/// the modules: `<modules dir>/<id>/ui/web`.
pub fn module_web_dir(modules_dir: &Path, id: &str) -> PathBuf {
    modules_dir.join(id).join("ui").join("web")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::path::PathBuf;

    fn temp(name: &str) -> PathBuf {
        let root = std::env::temp_dir().join(format!("reviewer-pages-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        root
    }

    #[tokio::test]
    async fn deep_links_get_the_page_and_never_shadow_the_api_or_files() {
        use axum::body::to_bytes;
        use tower::ServiceExt;
        let web = temp("web");
        fs::write(web.join("index.html"), "INDEX").unwrap();
        fs::write(web.join("app.js"), "JS").unwrap();
        fs::create_dir_all(web.join("js")).unwrap();
        fs::write(web.join("js/api.js"), "API-JS").unwrap();
        let api = axum::Router::new().route("/make", axum::routing::get(|| async { "API-MAKE" }));
        let pages = ["/make", "/make/{*rest}", "/costs", "/clients", "/clients/{*rest}"];
        let module = temp("module-web");
        fs::write(module.join("index.js"), "MODULE-JS").unwrap();
        let app = axum::Router::new().nest("/api", api).merge(app_routes(&web, &pages, &[("costs", module.clone())]));
        let get = |path: &'static str| {
            let app = app.clone();
            async move {
                let res = app.oneshot(axum::http::Request::get(path).body(axum::body::Body::empty()).unwrap()).await.unwrap();
                let status = res.status();
                (status.as_u16(), String::from_utf8(to_bytes(res.into_body(), 1 << 20).await.unwrap().to_vec()).unwrap())
            }
        };
        for path in ["/make", "/make/6f1c0b52-8a5e-4c55-9d7c-2a9b8f3c1d00", "/make/x/y", "/costs", "/clients", "/clients/0b6b9a52-1111-4c55-9d7c-2a9b8f3c1d00"] {
            assert_eq!(get(path).await, (200, "INDEX".to_string()), "{path}");
        }
        assert_eq!(get("/").await, (200, "INDEX".to_string()));
        assert_eq!(get("/app.js").await, (200, "JS".to_string()));
        assert_eq!(get("/js/api.js").await, (200, "API-JS".to_string()));
        assert_eq!(get("/api/make").await, (200, "API-MAKE".to_string()));
        assert_eq!(get("/missing.css").await.0, 404);
        assert_eq!(get("/api/nothing").await.0, 404);
        // A module's web folder, at its own path only while it is on.
        assert_eq!(get("/js/modules/costs/index.js").await, (200, "MODULE-JS".to_string()));
        assert_eq!(get("/js/modules/clients/index.js").await.0, 404);
        fs::remove_dir_all(web).unwrap();
        fs::remove_dir_all(module).unwrap();
    }
}
