use za_core::shell::{Segment, command_args};

pub(super) fn applies(segment: &Segment) -> bool {
    command_args(segment).is_some_and(|(cmd, args)| migration(&cmd, &args))
}

/// Использовать код проекта для оценки миграций до одобрения нельзя.
/// Отдельно различаем читающие команды тех же инструментов.
fn migration(cmd: &str, args: &[String]) -> bool {
    let has = |word: &str| args.iter().any(|arg| arg == word);
    let pair = |a: &str, b: &str| args.windows(2).any(|s| s[0] == a && s[1] == b);
    match cmd {
        "alembic" => has("upgrade") || has("downgrade") || has("stamp"),
        "flyway" => has("migrate") || has("clean") || has("undo"),
        "liquibase" => has("update") || has("rollback") || has("drop-all"),
        "prisma" | "npx" | "pnpm" | "yarn" | "bunx" if cmd == "prisma" || has("prisma") => {
            pair("migrate", "deploy")
                || pair("migrate", "dev")
                || pair("migrate", "reset")
                || pair("db", "push")
        }
        "sqlx" | "cargo-sqlx" | "cargo" if cmd != "cargo" || has("sqlx") => {
            (has("migrate") && (has("run") || has("revert")))
                || ((has("database") || has("db")) && (has("reset") || has("drop") || has("setup")))
        }
        "dotnet" => has("ef") && pair("database", "update"),
        "python" | "python3" | "py" => {
            has("migrate")
                && (has("django")
                    || args
                        .iter()
                        .any(|s| s.rsplit(['/', '\\']).next() == Some("manage.py")))
        }
        "django-admin" | "manage.py" => has("migrate"),
        "rails" | "rake" => has("db:migrate") || has("db:rollback") || has("db:reset"),
        "php" => {
            has("artisan")
                && args
                    .iter()
                    .any(|s| s == "migrate" || s.starts_with("migrate:"))
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use za_core::shell::{
        Dialect::{Bash as B, PowerShell as P},
        segments,
    };
    #[test]
    fn applying_migrations_is_distinct_from_inspection() {
        for dialect in [B, P] {
            for cmd in [
                "alembic upgrade head",
                "sqlx migrate run",
                "cargo sqlx migrate run",
                "cargo sqlx migrate --source sql revert",
                "sqlx db reset",
                "sqlx database drop",
                "npx prisma migrate deploy",
                "python manage.py migrate",
                "flyway migrate",
                "dotnet ef database update",
                "php artisan migrate:fresh",
                "rails db:rollback",
            ] {
                assert!(segments(cmd, dialect).iter().any(applies), "{cmd}");
            }
            for cmd in [
                "alembic current",
                "sqlx migrate info",
                "cargo sqlx migrate info",
                "cargo run --bin migrate",
                "npx prisma migrate status",
                "python manage.py showmigrations",
                "echo migrate",
                "cargo test migration",
            ] {
                assert!(!segments(cmd, dialect).iter().any(applies), "{cmd}");
            }
        }
    }
}
