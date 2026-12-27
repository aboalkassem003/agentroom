use std::time::Duration;

use mongodb::{
    Client, Database, IndexModel,
    bson::doc,
    options::{ClientOptions, IndexOptions},
};

use crate::models::{
    agent::Agent, connection::Connection, group::Group, message::Message, user::User,
};

/// Connects and pings, so a bad URI or unreachable cluster fails at boot.
pub async fn connect(uri: &str, db_name: &str) -> mongodb::error::Result<Database> {
    let mut options = ClientOptions::parse(uri).await?;
    options.server_selection_timeout = Some(Duration::from_secs(5));
    options.app_name = Some("agentroom".into());
    let db = Client::with_options(options)?.database(db_name);
    db.run_command(doc! { "ping": 1 }).await?;
    Ok(db)
}

/// Creates indexes. Idempotent: safe to run on every boot.
pub async fn ensure_indexes(db: &Database) -> mongodb::error::Result<()> {
    let unique = || IndexOptions::builder().unique(true).build();
    let index = |keys, options: Option<IndexOptions>| {
        IndexModel::builder().keys(keys).options(options).build()
    };

    db.collection::<User>(User::COLLECTION)
        .create_index(index(doc! { "email": 1 }, Some(unique())))
        .await?;

    db.collection::<Connection>(Connection::COLLECTION)
        .create_index(index(doc! { "owner_id": 1, "created_at": -1 }, None))
        .await?;

    let agents = db.collection::<Agent>(Agent::COLLECTION);
    agents
        .create_index(index(doc! { "owner_id": 1, "name_key": 1 }, Some(unique())))
        .await?;
    agents
        .create_index(index(doc! { "connection_id": 1 }, None))
        .await?;

    db.collection::<Group>(Group::COLLECTION)
        .create_index(index(doc! { "owner_id": 1, "created_at": -1 }, None))
        .await?;

    let messages = db.collection::<Message>(Message::COLLECTION);
    // Serves `after_seq` reads and guarantees no two messages share a seq in a group.
    messages
        .create_index(index(doc! { "group_id": 1, "seq": 1 }, Some(unique())))
        .await?;
    // Idempotency: one message per (group, author, op_key). Partial, so messages
    // without an op_key are not indexed at all.
    messages
        .create_index(index(
            doc! { "group_id": 1, "author_id": 1, "op_key": 1 },
            Some(
                IndexOptions::builder()
                    .unique(true)
                    .partial_filter_expression(doc! { "op_key": { "$type": "string" } })
                    .build(),
            ),
        ))
        .await?;
    Ok(())
}

/// True when a write failed because of a unique index (Mongo error code 11000).
pub fn is_duplicate_key(err: &mongodb::error::Error) -> bool {
    use mongodb::error::{ErrorKind, WriteFailure};
    matches!(
        err.kind.as_ref(),
        ErrorKind::Write(WriteFailure::WriteError(e)) if e.code == 11000
    )
}
