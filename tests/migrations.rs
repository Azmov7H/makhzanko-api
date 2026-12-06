//! Checks that the migration pipeline applies to a real PostgreSQL database.
//!
//! CI provides one through the postgres service container and sets
//! DATABASE_URL. Locally, without a database, the test reports that it skipped
//! instead of failing.

use makhzanko_api::pg;

#[tokio::test]
async fn migrations_apply_and_are_idempotent() {
    let database_url = match std::env::var("DATABASE_URL") {
        Ok(url) if !url.is_empty() => url,
        _ => {
            eprintln!("skipping: DATABASE_URL is not set");
            return;
        }
    };

    let pool = pg::connect(&database_url, 5).await.expect("connect to postgres");

    // Twice, to prove a second run is a no-op rather than an error.
    pg::migrate(&pool).await.expect("first migration run");
    pg::migrate(&pool).await.expect("second migration run");

    let (value,): (String,) = sqlx::query_as("select value from app_meta where key = 'schema'")
        .fetch_one(&pool)
        .await
        .expect("app_meta row");

    assert_eq!(value, "bootstrap");

    pool.close().await;
}
