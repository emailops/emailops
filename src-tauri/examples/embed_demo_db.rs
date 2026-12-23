//! One-shot CLI that populates embeddings (and optionally initializes the
//! schema or seeds Yjs EO Docs) for a demo DB by calling the app's own
//! in-tree pipelines.
//!
//! Using the in-tree pipelines guarantees demo vectors land in the exact vector
//! space the running app queries, and EO Docs carry valid Yjs v1 CRDT updates.
//!
//! ```bash
//! cargo run --release --example embed_demo_db -- \
//!     --init-schema --demo-dir ".emailops-demo-data"
//! cargo run --release --example embed_demo_db -- \
//!     --seed-eo-docs --demo-dir ".emailops-demo-data" --lang en
//! cargo run --release --example embed_demo_db -- \
//!     --source-dir ".emailops-data" --demo-dir ".emailops-demo-data"
//! ```

use std::path::{Path, PathBuf};
use std::sync::Arc;

use clap::Parser;
use emailops_lib::db::shared_docs::NewSharedDoc;
use emailops_lib::models::shared_docs::{DocFolder, DocKind, DocStatus};
use emailops_lib::services::embeddings;
use emailops_lib::services::shared_docs::{crdt, import};
use emailops_lib::Database;
use yrs::{Doc, ReadTxn, StateVector, Transact, Xml, XmlElementPrelim, XmlFragment, XmlTextPrelim};

#[derive(Parser)]
#[command(name = "embed_demo_db")]
#[command(about = "Populate schema, EO Docs, and embeddings for the EmailOps demo DB")]
struct Cli {
    /// Source data dir that provides model GGUFs.
    #[arg(long = "source-dir", alias = "prod-dir")]
    source_dir: Option<PathBuf>,

    /// Target demo data dir holding the demo emailops.db.
    #[arg(long)]
    demo_dir: Option<PathBuf>,

    /// Only create `<demo-dir>/emailops.db` with this checkout's migrations
    /// applied, and no rows: the schema source `generate_demo_db.py` fills.
    #[arg(long)]
    init_schema: bool,

    /// Seed showcase EO Docs (Yjs v1 documents + spreadsheet + folder + version
    /// history + FTS index) into an already-generated demo DB. Idempotent.
    #[arg(long)]
    seed_eo_docs: bool,

    /// Demo locale for `--seed-eo-docs` (`en` or `es`).
    #[arg(long, default_value = "en")]
    lang: String,
}

fn home() -> PathBuf {
    dirs::home_dir().expect("HOME not set")
}

fn default_source_dir() -> PathBuf {
    std::env::var("EMAILOPS_DATA_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|_| PathBuf::from(".emailops-data"))
}

fn default_demo_dir() -> PathBuf {
    home().join("Library/Application Support/com.emailops.app-demo")
}

fn now_secs() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64
}

enum Block<'a> {
    Heading(&'a str),
    Paragraph(&'a str),
    Bullets(&'a [&'a str]),
}

/// Build a valid Yjs v1 update for an EO Docs text document (TipTap/ProseMirror
/// `body` XmlFragment). Deterministic client id keeps output reproducible.
fn build_doc_state(client_id: u64, blocks: &[Block<'_>]) -> Vec<u8> {
    let doc = Doc::with_client_id(client_id);
    let body = doc.get_or_insert_xml_fragment("body");
    {
        let mut txn = doc.transact_mut();
        for block in blocks {
            match block {
                Block::Heading(text) => {
                    let el = body.push_back(
                        &mut txn,
                        XmlElementPrelim::new("heading", [XmlTextPrelim::new(*text).into()]),
                    );
                    el.insert_attribute(&mut txn, "level", 2i32);
                }
                Block::Paragraph(text) => {
                    body.push_back(
                        &mut txn,
                        XmlElementPrelim::new("paragraph", [XmlTextPrelim::new(*text).into()]),
                    );
                }
                Block::Bullets(items) => {
                    let children: Vec<_> = items
                        .iter()
                        .map(|item| {
                            XmlElementPrelim::new(
                                "listItem",
                                [XmlElementPrelim::new("paragraph", [XmlTextPrelim::new(*item).into()]).into()],
                            )
                            .into()
                        })
                        .collect();
                    body.push_back(&mut txn, XmlElementPrelim::new("bulletList", children));
                }
            }
        }
    }
    let update = doc.transact().encode_state_as_update_v1(&StateVector::default());
    update
}

fn seed_eo_docs(db: &Database, lang: &str) -> Result<(), Box<dyn std::error::Error>> {
    let es = lang == "es";
    let account_id = if es { "demo-acct-work-es" } else { "demo-acct-work" };
    let owner_email = "ulises@emailopslabs.dev";
    let now = now_secs();

    // Folder for client specifications (idempotent).
    let folder_id = format!("demo-doc-folder-clients-{lang}");
    if db.get_doc_folder(&folder_id)?.is_none() {
        db.insert_doc_folder(&DocFolder {
            id: folder_id.clone(),
            account_id: account_id.to_string(),
            parent_id: None,
            name: if es {
                "Especificaciones de clientes".to_string()
            } else {
                "Client specs".to_string()
            },
            created_at: now - 14 * 86_400,
        })?;
    }

    // 1. Shared spec doc with Faro Logistics (2 versions: local + remote edit).
    let faro_doc_id = format!("demo-doc-faro-m6-{lang}");
    if db.get_shared_doc(&faro_doc_id)?.is_none() {
        let v1_blocks = if es {
            vec![
                Block::Heading("Faro Logistics — Especificación API de tarifas (M6)"),
                Block::Paragraph(
                    "Documento compartido para cerrar el alcance del hito M6: integración de tarifas de transportistas y registro de auditoría.",
                ),
                Block::Bullets(&[
                    "Caché local de 15 minutos por ruta y peso para evitar límites de API.",
                    "Cola de reintentos con backoff exponencial y tarifa plana de respaldo.",
                    "Registro de auditoría de administración con exportación CSV.",
                ]),
            ]
        } else {
            vec![
                Block::Heading("Faro Logistics — Carrier Rate API Spec (M6)"),
                Block::Paragraph(
                    "Shared working spec for milestone M6: carrier rate quoting, retry resilience, and the admin audit log.",
                ),
                Block::Bullets(&[
                    "15-minute local cache keyed by route and weight bracket.",
                    "Exponential-backoff retry queue with flat-rate fallback on carrier timeout.",
                    "Admin audit log capturing every rate override with CSV export.",
                ]),
            ]
        };
        let v1_state = build_doc_state(101, &v1_blocks);

        let mut v2_blocks = v1_blocks;
        v2_blocks.push(Block::Paragraph(if es {
            "Nota de Marisol: aprobado el alcance; objetivo de entrega en staging el próximo jueves."
        } else {
            "Note from Marisol: scope approved — targeting staging sign-off next Thursday."
        }));
        let v2_state = build_doc_state(102, &v2_blocks);

        let title = if es {
            "Faro Logistics — Especificación API de tarifas M6"
        } else {
            "Faro Logistics — M6 Rate API Spec"
        };
        let participants = vec![owner_email.to_string(), "marisol@farologistics.com".to_string()];
        db.insert_shared_doc(&NewSharedDoc {
            id: &faro_doc_id,
            account_id,
            kind: DocKind::Doc,
            title,
            state: &v2_state,
            status: DocStatus::Active,
            participants: &participants,
            now: now - 3 * 86_400,
        })?;
        db.set_shared_doc_folder(&faro_doc_id, Some(&folder_id))?;
        db.connection().execute(
            "UPDATE shared_docs SET consented_at = ?2, updated_at = ?3 WHERE id = ?1",
            rusqlite::params![faro_doc_id, now - 3 * 86_400, now - 86_400],
        )?;
        db.record_doc_version(&faro_doc_id, owner_email, "local", &v1_state, now - 3 * 86_400)?;
        db.record_doc_version(
            &faro_doc_id,
            "marisol@farologistics.com",
            "remote",
            &v2_state,
            now - 86_400,
        )?;
        let body_text = crdt::plain_text(&v2_state, DocKind::Doc)?;
        db.index_shared_doc(&faro_doc_id, title, &body_text)?;
    }

    // 2. Shared technical doc with Lumen Health.
    let lumen_doc_id = format!("demo-doc-lumen-search-{lang}");
    if db.get_shared_doc(&lumen_doc_id)?.is_none() {
        let blocks = if es {
            vec![
                Block::Heading("Lumen Health — Plan de índice /search"),
                Block::Paragraph(
                    "Diagnóstico de la latencia p95 (~1,8 s) tras el último despliegue y migración propuesta sin tiempo de inactividad.",
                ),
                Block::Bullets(&[
                    "Crear índice compuesto CONCURRENTLY sobre (org_id, updated_at DESC).",
                    "Limitar el tamaño de página por defecto a 50 registros con paginación por cursor.",
                    "Validar p95 < 120 ms en staging con dataset sintético de 500k filas.",
                ]),
            ]
        } else {
            vec![
                Block::Heading("Lumen Health — /search Index Migration Plan"),
                Block::Paragraph(
                    "Root-cause notes for the 1.8s p95 latency regression and the zero-downtime migration plan.",
                ),
                Block::Bullets(&[
                    "Create composite index CONCURRENTLY on (org_id, updated_at DESC).",
                    "Switch /search pagination to cursor-based pages capped at 50 rows.",
                    "Benchmark p95 under 120 ms in staging against 500k synthetic patient records.",
                ]),
            ]
        };
        let state = build_doc_state(201, &blocks);
        let title = if es {
            "Lumen Health — Plan de índice /search"
        } else {
            "Lumen Health — Search Index Migration Plan"
        };
        let participants = vec![owner_email.to_string(), "tomas@lumenhealth.eu".to_string()];
        db.insert_shared_doc(&NewSharedDoc {
            id: &lumen_doc_id,
            account_id,
            kind: DocKind::Doc,
            title,
            state: &state,
            status: DocStatus::Active,
            participants: &participants,
            now: now - 2 * 86_400,
        })?;
        db.set_shared_doc_folder(&lumen_doc_id, Some(&folder_id))?;
        db.connection().execute(
            "UPDATE shared_docs SET consented_at = ?2, updated_at = ?2 WHERE id = ?1",
            rusqlite::params![lumen_doc_id, now - 2 * 86_400],
        )?;
        db.record_doc_version(&lumen_doc_id, owner_email, "local", &state, now - 2 * 86_400)?;
        let body_text = crdt::plain_text(&state, DocKind::Doc)?;
        db.index_shared_doc(&lumen_doc_id, title, &body_text)?;
    }

    // 3. Top-level spreadsheet: 2026 Consulting Retainers & Quotes (with live SUM formula).
    let sheet_doc_id = format!("demo-sheet-retainers-{lang}");
    if db.get_shared_doc(&sheet_doc_id)?.is_none() {
        let rows: Vec<Vec<String>> = if es {
            vec![
                vec![
                    "Cliente".into(),
                    "Proyecto".into(),
                    "Importe (EUR)".into(),
                    "Estado".into(),
                ],
                vec![
                    "Faro Logistics".into(),
                    "Panel logístico M6".into(),
                    "4800".into(),
                    "Activo".into(),
                ],
                vec![
                    "Lumen Health".into(),
                    "Reescritura API Rust".into(),
                    "6500".into(),
                    "Activo".into(),
                ],
                vec![
                    "Bahía Studio".into(),
                    "Rediseño marketing".into(),
                    "5200".into(),
                    "Presupuestado".into(),
                ],
                vec![
                    "PrivacyHub".into(),
                    "Migración analítica".into(),
                    "8400".into(),
                    "Propuesta".into(),
                ],
                vec!["Total".into(), "".into(), "=SUMA(C2:C5)".into(), "".into()],
            ]
        } else {
            vec![
                vec![
                    "Client".into(),
                    "Engagement".into(),
                    "Value (EUR)".into(),
                    "Status".into(),
                ],
                vec![
                    "Faro Logistics".into(),
                    "Logistics Dashboard M6".into(),
                    "4800".into(),
                    "Active".into(),
                ],
                vec![
                    "Lumen Health".into(),
                    "Rust API Rewrite".into(),
                    "6500".into(),
                    "Active".into(),
                ],
                vec![
                    "Bahía Studio".into(),
                    "Marketing Site Rebuild".into(),
                    "5200".into(),
                    "Quoted".into(),
                ],
                vec![
                    "PrivacyHub".into(),
                    "Analytics Migration".into(),
                    "8400".into(),
                    "Proposal".into(),
                ],
                vec!["Total".into(), "".into(), "=SUM(C2:C5)".into(), "".into()],
            ]
        };
        let mut seq = 0usize;
        let state = import::sheet_state(&rows, || {
            seq += 1;
            format!("demo-rc-{seq:02}")
        });
        let title = if es {
            "Tarifas y contratos de consultoría 2026"
        } else {
            "2026 Consulting Retainers & Pipeline"
        };
        let participants = vec![owner_email.to_string()];
        db.insert_shared_doc(&NewSharedDoc {
            id: &sheet_doc_id,
            account_id,
            kind: DocKind::Sheet,
            title,
            state: &state,
            status: DocStatus::Active,
            participants: &participants,
            now: now - 86_400,
        })?;
        db.record_doc_version(&sheet_doc_id, owner_email, "local", &state, now - 86_400)?;
        let body_text = crdt::plain_text(&state, DocKind::Sheet)?;
        db.index_shared_doc(&sheet_doc_id, title, &body_text)?;
    }

    println!("[eo-docs] seeded demo EO Docs (lang={lang}) in {account_id}");
    Ok(())
}

fn ensure_models_symlink(source_dir: &Path, demo_dir: &Path) -> Result<(), Box<dyn std::error::Error>> {
    let src = source_dir.join("models");
    let dst = demo_dir.join("models");
    std::fs::create_dir_all(demo_dir)?;
    // If `<demo_dir>/models` already resolves (e.g. pre-linked in a worktree),
    // keep it even when `source_dir` has no local models directory.
    if dst.exists() {
        if !dst.is_symlink() {
            return Ok(());
        }
        let resolved = std::fs::read_link(&dst).ok();
        if resolved.as_ref().map(|p| p == &src).unwrap_or(false) || !src.exists() {
            return Ok(());
        }
        std::fs::remove_file(&dst)?;
    } else if dst.is_symlink() {
        // Broken symlink: remove and re-link below.
        std::fs::remove_file(&dst)?;
    }
    if !src.exists() {
        return Err(format!(
            "source models dir not found at {} — run the app at least once with that data dir",
            src.display()
        )
        .into());
    }
    emailops_lib::util::fs_link::link_file(&src, &dst)?;
    println!("[embed] linked {} -> {}", dst.display(), src.display());
    Ok(())
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let cli = Cli::parse();
    let source_dir = cli.source_dir.unwrap_or_else(default_source_dir);
    let demo_dir = cli.demo_dir.unwrap_or_else(default_demo_dir);

    if cli.init_schema {
        std::fs::create_dir_all(&demo_dir)?;
        Database::new(demo_dir.clone())?;
        println!("[embed] migrated an empty DB at {}", demo_dir.display());
        return Ok(());
    }

    let demo_db = demo_dir.join("emailops.db");
    if !demo_db.exists() {
        return Err(format!("demo DB not found at {} — run `make demo-db` first", demo_db.display()).into());
    }

    if cli.seed_eo_docs {
        let db = Database::new(demo_dir.clone())?;
        seed_eo_docs(&db, &cli.lang)?;
        return Ok(());
    }

    ensure_models_symlink(&source_dir, &demo_dir)?;

    println!("[embed] opening DB at {}", demo_dir.display());
    let db = Arc::new(Database::new(demo_dir.clone())?);

    // The embeddings pipeline resolves the embed GGUF via this preference.
    db.set_preference("app_data_dir", &demo_dir.to_string_lossy())?;

    let accounts = db.list_accounts()?;
    if accounts.is_empty() {
        println!("[embed] no accounts in demo DB — nothing to do.");
        return Ok(());
    }

    for acc in accounts {
        println!("[embed] embedding emails for {} ({})", acc.email, acc.id);
        const MAX_BATCHES: u32 = 10_000;
        let mut total = 0u32;
        for _ in 0..MAX_BATCHES {
            let n = embeddings::generate_embeddings(&db, Some(&acc.id), None, 64, Some(&acc.email)).await?;
            if n == 0 {
                break;
            }
            total += n;
            println!("[embed]   +{n} (total {total})");
        }
        println!("[embed]   -> {total} embeddings for {}", acc.email);
    }

    println!("[embed] done.");
    emailops_lib::services::ai::shutdown_and_exit(0)
}
