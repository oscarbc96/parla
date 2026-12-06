//! Demo data for tests and development.

use parla_protocol::{ConversationKind, CreateConversation, PostMessage};

use super::Storage;
use super::error::Result;
use super::types::{NewUser, Seed};

/// One workspace, three users (`alice` owner, `bob`, `carol`), a public
/// channel with everyone, a public channel, a private channel (alice, bob),
/// and direct conversations, with a few messages. Fails with `conflict` if
/// the organisation already exists.
pub fn seed_demo(s: &dyn Storage) -> Result<Seed> {
    let org = s.create_org("Demo")?;
    let ws = s.create_workspace("Demo")?.id;
    let mut users = vec![];
    for (h, name, role) in [
        ("alice", "Alice", "owner"),
        ("bob", "Bob", "member"),
        ("carol", "Carol", "member"),
    ] {
        let u = s.create_user(NewUser {
            handle: h.into(),
            email: Some(format!("{h}@example.org")),
            display_name: name.into(),
            org_role: if role == "owner" {
                "owner".into()
            } else {
                String::new()
            },
            ..NewUser::default()
        })?;
        s.add_workspace_member(&ws, &u.id, role)?;
        users.push(u);
    }
    let (a, b, c) = (
        users[0].id.clone(),
        users[1].id.clone(),
        users[2].id.clone(),
    );
    let chan = |name: &str, kind: ConversationKind, members: Vec<String>| CreateConversation {
        kind: Some(kind),
        name: Some(name.into()),
        member_ids: members,
        ..Default::default()
    };
    let general = s
        .create_conversation(
            &ws,
            &a,
            chan(
                "general",
                ConversationKind::Channel,
                vec![b.clone(), c.clone()],
            ),
        )?
        .value;
    s.set_general_channel(&ws, &general.id)?;
    let random = s
        .create_conversation(&ws, &a, chan("random", ConversationKind::Channel, vec![]))?
        .value;
    let leads = s
        .create_conversation(
            &ws,
            &a,
            chan("leads", ConversationKind::Private, vec![b.clone()]),
        )?
        .value;
    let dm = s.open_direct(&ws, &a, std::slice::from_ref(&b))?.value;
    s.post_message(
        &ws,
        &a,
        &general.id,
        PostMessage::text("Welcome to the demo workspace."),
    )?;
    s.post_message(&ws, &b, &general.id, PostMessage::text("Hello everyone."))?;
    s.post_message(&ws, &a, &leads.id, PostMessage::text("Private planning."))?;
    s.post_message(&ws, &b, &dm.id, PostMessage::text("Hi Alice."))?;
    let conversations = s.list_conversations(&ws, &a)?;
    let _ = random;
    Ok(Seed {
        org,
        workspace: ws,
        users,
        conversations,
    })
}
