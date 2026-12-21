//! SEC-039. Предпросмотр без исполнения SQL и подключения к сервисам.
use std::path::Path;
use za_core::paths::Roots;
pub use za_tools::sqlx::Report;

pub async fn preview(home: &Path, project: &Path, database: &str) -> Report {
    let (home, project, name) = (home.to_owned(), project.to_owned(), database.to_owned());
    tokio::task::spawn_blocking(move || {
        let roots = Roots::canonical(&project, &home)
            .ok()
            .and_then(|r| crate::home::with_user_home(r).ok());
        za_tools::sqlx::preview(roots.as_ref(), &name)
    })
    .await
    .unwrap_or_else(|_| za_tools::sqlx::preview(None, ""))
}
