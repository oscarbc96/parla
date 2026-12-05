//! P9.60 notifications that reach people: the mobile idle setting and due
//! reminders in the activity view.

use serde_json::json;

use crate::ctx::Ctx;
use crate::{Check, Res, chk, ensure};

pub fn reg(v: &mut Vec<Check>) {
    chk!(
        v,
        "P9.60.3-mobile-idle-setting",
        Must,
        None,
        1,
        "notification settings carry mobile_after_idle_minutes (0, 1, 2, 5, 10 or 30); other values are 400",
        mobile_idle_setting
    );
    chk!(
        v,
        "P9.60.1-reminder-activity",
        Must,
        None,
        1,
        "the activity view knows the type reminder_due (200) and refuses an unknown type (400), and its page carries the unread count",
        reminder_activity
    );
}

const IDLE_CHOICES: [u64; 6] = [0, 1, 2, 5, 10, 30];

async fn mobile_idle_setting(c: &Ctx) -> Res {
    let path = "/v1/me/notification-settings";
    let cur = c.get(0, path).await?.ok(200)?;
    let before = cur["mobile_after_idle_minutes"].as_u64();
    ensure!(
        before.is_some_and(|m| IDLE_CHOICES.contains(&m)),
        "mobile_after_idle_minutes is missing or not a choice: {cur}"
    );
    let before = before.unwrap_or(1);
    let res = async {
        let other = if before == 5 { 10 } else { 5 };
        let r = c
            .put(0, path, json!({"mobile_after_idle_minutes": other}))
            .await?
            .ok(200)?;
        ensure!(
            r["mobile_after_idle_minutes"] == other,
            "the new value did not come back: {r}"
        );
        for bad in [json!(3), json!(31), json!("5"), json!(null)] {
            let r = c
                .put(0, path, json!({"mobile_after_idle_minutes": bad}))
                .await?;
            ensure!(r.status == 400, "{bad} answered {}", r.status);
        }
        Ok(())
    }
    .await;
    let _ = c
        .put(0, path, json!({"mobile_after_idle_minutes": before}))
        .await;
    res
}

async fn reminder_activity(c: &Ctx) -> Res {
    let page = c
        .get(0, &c.w("/activity?types=reminder_due"))
        .await?
        .ok(200)?;
    ensure!(page["items"].is_array(), "items missing: {page}");
    ensure!(page["unread"].is_u64(), "unread missing: {page}");
    let r = c.get(0, &c.w("/activity?types=reminder_nope")).await?;
    ensure!(
        r.status == 400,
        "an unknown activity type answered {}",
        r.status
    );
    c.post(
        0,
        &c.w("/activity/read"),
        json!({"all": true, "types": "reminder_due"}),
    )
    .await?
    .ok(200)?;
    Ok(())
}
