use std::collections::HashMap;

use tauri::State;

use crate::commands::run_blocking;
use crate::models::error::AppError;
use crate::models::{CompanyContactsGroup, Contact, ContactDetail, ContactsPage, ContactsQuery};
use crate::services::contacts;
use crate::AppState;

/// Legacy command kept for backward compatibility. The frontend uses
/// `list_contacts` now; this still returns a flat list (no enrichment) for
/// any external caller that may still depend on it.
#[tauri::command]
pub async fn get_contacts(state: State<'_, AppState>, account_id: String) -> Result<Vec<Contact>, AppError> {
    let db = state.db.clone();
    run_blocking(move || contacts::get_contacts(&db, &account_id)).await
}

/// Paginated, sortable, filterable contacts list (Phase 1+2).
#[tauri::command]
pub async fn list_contacts(
    state: State<'_, AppState>,
    account_id: String,
    query: Option<ContactsQuery>,
) -> Result<ContactsPage, AppError> {
    let db = state.db.clone();
    let query = query.unwrap_or_default();
    run_blocking(move || contacts::list_contacts(&db, &account_id, &query)).await
}

/// Detail payload for the contact drawer (Phase 3.1).
#[tauri::command]
pub async fn get_contact_detail(
    state: State<'_, AppState>,
    account_id: String,
    address: String,
) -> Result<Option<ContactDetail>, AppError> {
    let db = state.db.clone();
    run_blocking(move || contacts::get_contact_detail(&db, &account_id, &address)).await
}

/// Group contacts by their derived company tag (Phase 4.5).
#[tauri::command]
pub async fn list_contacts_by_company(
    state: State<'_, AppState>,
    account_id: String,
) -> Result<Vec<CompanyContactsGroup>, AppError> {
    let db = state.db.clone();
    run_blocking(move || contacts::list_contacts_by_company(&db, &account_id)).await
}

/// Lowercased address → the name it uses when it writes to the account, for
/// naming the recipients of the user's own messages in inbox rows.
#[tauri::command]
pub async fn get_sender_names(
    state: State<'_, AppState>,
    account_id: String,
) -> Result<HashMap<String, String>, AppError> {
    let db = state.db.clone();
    run_blocking(move || contacts::get_sender_names(&db, &account_id)).await
}

/// The account's organization domain, or `None` for a free personal provider.
#[tauri::command]
pub async fn get_organization_domain(
    state: State<'_, AppState>,
    account_id: String,
) -> Result<Option<String>, AppError> {
    let db = state.db.clone();
    run_blocking(move || contacts::account_organization_domain(&db, &account_id)).await
}
