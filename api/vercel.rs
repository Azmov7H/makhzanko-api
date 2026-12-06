//! Vercel function entry point. The real work lives in `vercel_entry` so the
//! default binary can serve the function too, whichever one the builder runs.

use makhzanko_api::vercel_entry;

#[tokio::main]
async fn main() -> Result<(), vercel_runtime::Error> {
    vercel_entry::run_vercel().await
}
