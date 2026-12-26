use aitvaras_model::{ChatId, ProjectId};
use aitvaras_store::chats::{self, ChatStatus};

pub async fn conversation_send(
    store: &aitvaras_store::Store,
    a: ChatId,
    b: ChatId,
    p: ProjectId,
) -> aitvaras_model::conversation::Message {
    use aitvaras_model::conversation::{Draft, Kind, Message, Status, grants};
    use aitvaras_store::conversation as mail;
    store
        .write(move |ctx| {
            ctx.set_grant(&grants(p, a, b)[1], true)?;
            chats::set_status(ctx, a, ChatStatus::Running, None)?;
            let m = Message {
                id: ctx.ids().new_uuid(),
                project: p,
                source: a,
                draft: Draft {
                    chat: b,
                    text: "Report".into(),
                    kind: Kind::Info,
                    reply_to: None,
                    wake_on_receipt: false,
                    topic: None,
                },
                status: Status::Queued,
                permission: mail::permission(ctx.conn(), p, a, b, None)?.unwrap(),
                reported: false,
                dispatched: false,
            };
            let length = chats::get(ctx.conn(), a)?.unwrap().rows;
            mail::insert(ctx, a, length, &m)?;
            chats::set_status(ctx, a, ChatStatus::Idle, None)?;
            Ok(m)
        })
        .await
        .unwrap()
}
