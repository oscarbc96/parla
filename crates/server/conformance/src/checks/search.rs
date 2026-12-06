//! P9.3 search.

use serde_json::json;

use super::files::upload;
use crate::ctx::{Ctx, ts_of};
use crate::{Check, Res, chk, ensure};

pub fn reg(v: &mut Vec<Check>) {
    chk!(
        v,
        "P9.3-messages",
        Must,
        Some("search"),
        1,
        "q finds a message, snippet marks the match with U+0002 and U+0003",
        messages
    );
    chk!(
        v,
        "P9.3-scope",
        Must,
        Some("search"),
        2,
        "private conversations are searched for their members only, public ones are marked when not joined; deleted messages are not found",
        scope
    );
    chk!(
        v,
        "P9.3-filters",
        Must,
        Some("search"),
        2,
        "in, from, has, is, before and after narrow the result",
        filters
    );
    chk!(
        v,
        "P9.3-bad-params",
        Must,
        Some("search"),
        1,
        "a bad has, is, sort or cursor is 400",
        bad_params
    );
    chk!(
        v,
        "P9.3-paging",
        Must,
        Some("search"),
        1,
        "limit and next_cursor page the results without repeats",
        paging
    );
    chk!(
        v,
        "P9.3-plain-words",
        Must,
        Some("search"),
        1,
        "operators typed by the user are plain words and never an error",
        plain_words
    );
    chk!(
        v,
        "P9.3-query-limits",
        Must,
        Some("search"),
        1,
        "q over 512 bytes or 32 terms is 400",
        query_limits
    );
    chk!(
        v,
        "P9.3-prefix-and-case",
        Must,
        Some("search"),
        1,
        "the last word matches as a prefix; case is ignored",
        prefix_case
    );
    chk!(
        v,
        "P9.3-files",
        Must,
        Some("search"),
        1,
        "file search matches names and names the message",
        file_search
    );
    chk!(
        v,
        "P9.3-conversations",
        Must,
        Some("search"),
        1,
        "conversation search treats % and _ literally",
        conv_search
    );
}

fn word(c: &Ctx, p: &str) -> String {
    c.uniq(p).replace('-', "")
}

async fn search(c: &Ctx, u: usize, q: &str) -> Result<serde_json::Value, crate::Fail> {
    c.get(u, &c.w(&format!("/search/messages?{q}")))
        .await?
        .ok(200)
}

fn tss(j: &serde_json::Value) -> Vec<u64> {
    j["items"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|i| ts_of(&i["message"]))
        .collect()
}

async fn messages(c: &Ctx) -> Res {
    let conv = c.channel(0, "channel", &[]).await?;
    let w = word(c, "needle");
    let m = c
        .say(0, &conv, &format!("find the {w} in this sentence"))
        .await?;
    let j = search(c, 0, &format!("q={w}")).await?;
    ensure!(tss(&j) == vec![ts_of(&m)], "results {:?}", tss(&j));
    let it = &j["items"][0];
    let snip = it["snippet"].as_str().unwrap_or("");
    ensure!(
        snip.contains('\u{2}') && snip.contains('\u{3}'),
        "snippet {snip:?} has no match markers"
    );
    ensure!(it["rank"].is_number(), "rank missing");
    ensure!(
        it["message"]["conversation"] == conv.as_str(),
        "message in the result"
    );
    Ok(())
}

async fn scope(c: &Ctx) -> Res {
    let w = word(c, "secret");
    let private = c.channel(0, "private", &[]).await?;
    let public = c.channel(0, "channel", &[]).await?;
    let gone = c.say(0, &public, &format!("{w} deleted soon")).await?;
    c.say(0, &private, &format!("{w} private")).await?;
    c.say(0, &public, &format!("{w} public unjoined")).await?;
    // A person outside the conversations finds the public one, marked as not
    // joined, and nothing of the private one.
    let seen = search(c, 1, &format!("q={w}")).await?;
    let items = seen["items"].as_array().cloned().unwrap_or_default();
    ensure!(
        items.len() == 2
            && items
                .iter()
                .all(|i| i["message"]["conversation"] == public.as_str() && i["joined"] == false),
        "a non-member found {items:?}"
    );
    ensure!(
        tss(&search(c, 0, &format!("q={w}")).await?).len() == 3,
        "the author did not find all three"
    );
    c.delete(
        0,
        &c.w(&format!(
            "/conversations/{public}/messages/{}",
            ts_of(&gone)
        )),
    )
    .await?;
    ensure!(
        tss(&search(c, 0, &format!("q={w}")).await?).len() == 2,
        "a deleted message is still found"
    );
    Ok(())
}

async fn filters(c: &Ctx) -> Res {
    let w = word(c, "filt");
    let a = c.channel(0, "channel", &[1]).await?;
    let b = c.channel(0, "channel", &[1]).await?;
    let m1 = c.say(0, &a, &format!("{w} one")).await?;
    let m2 = c
        .say(1, &a, &format!("{w} two https://example.org/page"))
        .await?;
    let m3 = c.say(0, &b, &format!("{w} three")).await?;
    let q = |extra: &str| format!("q={w}&{extra}");
    ensure!(
        tss(&search(c, 0, &q(&format!("in={a}"))).await?).len() == 2,
        "in"
    );
    ensure!(
        tss(&search(c, 0, &q(&format!("from={}", c.uid(1)))).await?) == vec![ts_of(&m2)],
        "from"
    );
    ensure!(
        tss(&search(c, 0, &q(&format!("in={a}&in={b}"))).await?).len() == 3,
        "repeated in"
    );
    ensure!(
        tss(&search(c, 0, &q("has=link")).await?) == vec![ts_of(&m2)],
        "has=link"
    );
    ensure!(
        tss(&search(c, 0, &q(&format!("before={}", ts_of(&m3)))).await?).len() == 2,
        "before is exclusive"
    );
    ensure!(
        tss(&search(c, 0, &q(&format!("after={}", ts_of(&m1)))).await?).len() == 2,
        "after is exclusive"
    );
    let j = search(c, 0, &q("sort=newest")).await?;
    ensure!(
        tss(&j) == vec![ts_of(&m3), ts_of(&m2), ts_of(&m1)],
        "sort=newest {:?}",
        tss(&j)
    );
    let j = search(c, 0, &format!("in={a}")).await?;
    ensure!(
        tss(&j) == vec![ts_of(&m2), ts_of(&m1)],
        "no q: newest first, got {:?}",
        tss(&j)
    );
    Ok(())
}

async fn bad_params(c: &Ctx) -> Res {
    for q in [
        "q=x&has=banana",
        "q=x&is=banana",
        "q=x&sort=banana",
        "q=x&cursor=%00bad",
    ] {
        let r = c.get(0, &c.w(&format!("/search/messages?{q}"))).await?;
        ensure!(r.status == 400, "`{q}` answered {}", r.status);
    }
    Ok(())
}

async fn paging(c: &Ctx) -> Res {
    let w = word(c, "page");
    let conv = c.channel(0, "channel", &[]).await?;
    for i in 0..5 {
        c.say(0, &conv, &format!("{w} {i}")).await?;
    }
    let mut seen = vec![];
    let mut cursor = String::new();
    for _ in 0..10 {
        let j = search(c, 0, &format!("q={w}&limit=2{cursor}")).await?;
        ensure!(
            j["items"].as_array().is_some_and(|a| a.len() <= 2),
            "limit ignored"
        );
        seen.extend(tss(&j));
        match j["next_cursor"].as_str() {
            Some(n) => cursor = format!("&cursor={n}"),
            None => break,
        }
    }
    let mut u = seen.clone();
    u.sort_unstable();
    u.dedup();
    ensure!(seen.len() == 5 && u.len() == 5, "paging saw {seen:?}");
    Ok(())
}

async fn plain_words(c: &Ctx) -> Res {
    for q in [
        "\"unbalanced",
        "a OR b",
        "title:foo",
        "foo*",
        "-",
        "NEAR(a b)",
        "a AND",
        "(",
        "%",
    ] {
        let enc = super::messages::pct(q);
        let r = c.get(0, &c.w(&format!("/search/messages?q={enc}"))).await?;
        ensure!(r.status == 200, "q `{q}` answered {}", r.status);
    }
    Ok(())
}

async fn query_limits(c: &Ctx) -> Res {
    let r = c
        .get(0, &c.w(&format!("/search/messages?q={}", "a".repeat(513))))
        .await?;
    ensure!(r.status == 400, "a 513 byte query answered {}", r.status);
    let many = (0..33)
        .map(|i| format!("w{i}"))
        .collect::<Vec<_>>()
        .join("+");
    let r = c
        .get(0, &c.w(&format!("/search/messages?q={many}")))
        .await?;
    ensure!(r.status == 400, "a 33 term query answered {}", r.status);
    Ok(())
}

async fn prefix_case(c: &Ctx) -> Res {
    let w = word(c, "Prefixword");
    let conv = c.channel(0, "channel", &[]).await?;
    let m = c.say(0, &conv, &format!("Some {w} here")).await?;
    let lower = w.to_lowercase();
    let j = search(c, 0, &format!("q=some+{}", &lower[..lower.len() - 3])).await?;
    ensure!(
        tss(&j) == vec![ts_of(&m)],
        "prefix/case results {:?}",
        tss(&j)
    );
    Ok(())
}

async fn file_search(c: &Ctx) -> Res {
    let w = word(c, "report");
    let conv = c.channel(0, "channel", &[]).await?;
    let f = upload(
        c,
        0,
        &format!("{w}.txt"),
        "text/plain",
        b"contents".to_vec(),
    )
    .await?;
    let m = c
        .post_body(0, &conv, json!({"text": "here", "files": [f["id"]]}))
        .await?
        .ok(201)?;
    let j = c
        .get(0, &c.w(&format!("/search/files?q={w}")))
        .await?
        .ok(200)?;
    let it = &j["items"][0];
    ensure!(
        it["file"]["id"] == f["id"] && it["conversation"] == conv.as_str() && it["ts"] == m["ts"],
        "file hit {j}"
    );
    ensure!(it["author"] == c.uid(0), "author {}", it["author"]);
    Ok(())
}

async fn conv_search(c: &Ctx) -> Res {
    let n = c.uniq("find");
    let a = c
        .post(
            0,
            &c.w("/conversations"),
            json!({"kind": "channel", "name": n}),
        )
        .await?
        .ok(201)?;
    let j = c
        .get(0, &c.w(&format!("/search/conversations?q={}", &n[2..])))
        .await?
        .ok(200)?;
    ensure!(
        j["items"]
            .as_array()
            .is_some_and(|i| i.iter().any(|x| x["id"] == a["id"])),
        "conversation not found: {j}"
    );
    let j = c
        .get(0, &c.w("/search/conversations?q=%25"))
        .await?
        .ok(200)?;
    ensure!(
        !j["items"]
            .as_array()
            .is_some_and(|i| i.iter().any(|x| x["id"] == a["id"])),
        "% matched as a wildcard"
    );
    Ok(())
}
