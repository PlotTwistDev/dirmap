//! The admin site's Downloads pages: overview with filters and charts, release performance,
//! campaigns, estimated history and export. Data from [`crate::downloads`].
//!
//! Charts are drawn here as SVG (no scripts), each with hover text on every point or bar and the
//! numbers in a table or list next to it.

use super::{A, day};
use crate::downloads::{self as dl, Count, Filter, Slice};
use crate::reports::{csv_field, money_text};
use crate::web::{Form, encode, esc, iso_day, parse_form};
use crate::{Ctx, Db, Net, Req, Resp};
use filescape_licence::DAY;

/// Chart colours: one per operating system, the same on every chart; light and dark steps.
const STYLE: &str = "<style>\
:root{--s1:#257de0;--s2:#f47230;--s3:#00b894;--s4:#6a4ce2;--grid:#e3e6ea}\
@media (prefers-color-scheme:dark){:root{--s1:#338ced;--s2:#e76624;--s3:#00a888;--s4:#9887ef;--grid:#2c3036}}\
.sub{display:flex;gap:14px;flex-wrap:wrap;margin:-6px 0 14px}.sub a{text-decoration:none}.sub a.on{color:var(--fg);font-weight:600}\
.chart{width:100%;height:auto;display:block}.chart text{fill:var(--mute);font-size:11px}.chart .g{stroke:var(--grid);stroke-width:1}\
.chart .hit{fill:transparent}.chart .hit:hover{fill:var(--line);opacity:.5}\
.legend{display:flex;gap:16px;flex-wrap:wrap;font-size:13px;margin:6px 0}.legend i{display:inline-block;width:10px;height:10px;border-radius:50%;margin-right:6px;vertical-align:-1px}\
.bars{display:grid;gap:8px}.bars>div{display:grid;grid-template-columns:minmax(90px,1fr) auto;gap:2px 10px;font-size:14px}.bars .track{grid-column:1/3;height:8px;border-radius:4px;background:var(--line);overflow:hidden}\
.bars .track i{display:block;height:100%;border-radius:4px}.bars small{color:var(--mute)}\
.grid2{display:grid;grid-template-columns:repeat(auto-fit,minmax(300px,1fr));gap:12px 28px}\
.up{color:var(--good)}.down{color:var(--bad)}.est{font-size:12px;border:1px dashed var(--line);border-radius:999px;padding:0 7px;color:var(--mute);white-space:nowrap}\
</style>";

fn os_colour(os: &str) -> &'static str {
    match os {
        "windows" => "var(--s1)",
        "macos" => "var(--s2)",
        "linux" => "var(--s3)",
        _ => "var(--s4)",
    }
}

/// A person-friendly name for a stored value.
fn label(dim: &str, key: &str) -> String {
    let s = match (dim, key) {
        (_, "unknown") => "Unknown",
        ("os", "windows") => "Windows",
        ("os", "macos") => "macOS",
        ("os", "linux") => "Linux",
        ("arch", "x64") => "x64",
        ("arch", "arm64") => "ARM64",
        ("arch", "universal") => "Universal (Apple silicon and Intel)",
        ("channel", "stable") => "Stable",
        ("channel", "beta") => "Beta",
        ("channel", "development") => "Development",
        ("kind", "download") => "New download (browser)",
        ("kind", "update") => "From the app's update notice",
        ("kind", "cli") => "Command line (curl, wget…)",
        ("kind", "bot") => "Bot or crawler",
        ("kind", "preview") => "Link preview",
        ("kind", "prefetch") => "Browser prefetch",
        ("kind", "internal") => "Internal testing",
        ("source", "website") => "filescape.app",
        ("source", "app") => "Filescape app",
        ("source", "account") => "Customer account",
        ("source", "docs") => "Help Centre",
        ("source", "referral") => "Another website",
        ("source", "direct") => "Direct (no referrer)",
        ("country", c) => return country_name(c),
        ("ref_host", h) => return h.to_string(),
        ("package", "tar.gz") => ".tar.gz",
        ("package", p) => return p.to_ascii_uppercase().replace("APPIMAGE", "AppImage"),
        _ => key,
    };
    s.to_string()
}

/// A country's name from its two-letter code (as Cloudflare gives it), with the code.
fn country_name(code: &str) -> String {
    const NAMES: &[(&str, &str)] = &[
        ("AE", "United Arab Emirates"), ("AR", "Argentina"), ("AT", "Austria"), ("AU", "Australia"), ("BD", "Bangladesh"), ("BE", "Belgium"),
        ("BG", "Bulgaria"), ("BR", "Brazil"), ("BY", "Belarus"), ("CA", "Canada"), ("CH", "Switzerland"), ("CL", "Chile"), ("CN", "China"),
        ("CO", "Colombia"), ("CZ", "Czechia"), ("DE", "Germany"), ("DK", "Denmark"), ("EE", "Estonia"), ("EG", "Egypt"), ("ES", "Spain"),
        ("FI", "Finland"), ("FR", "France"), ("GB", "United Kingdom"), ("GR", "Greece"), ("HK", "Hong Kong"), ("HR", "Croatia"), ("HU", "Hungary"),
        ("ID", "Indonesia"), ("IE", "Ireland"), ("IL", "Israel"), ("IN", "India"), ("IR", "Iran"), ("IS", "Iceland"), ("IT", "Italy"), ("JP", "Japan"),
        ("KE", "Kenya"), ("KR", "South Korea"), ("KZ", "Kazakhstan"), ("LT", "Lithuania"), ("LU", "Luxembourg"), ("LV", "Latvia"), ("MA", "Morocco"),
        ("MX", "Mexico"), ("MY", "Malaysia"), ("NG", "Nigeria"), ("NL", "Netherlands"), ("NO", "Norway"), ("NZ", "New Zealand"), ("PE", "Peru"),
        ("PH", "Philippines"), ("PK", "Pakistan"), ("PL", "Poland"), ("PT", "Portugal"), ("RO", "Romania"), ("RS", "Serbia"), ("RU", "Russia"),
        ("SA", "Saudi Arabia"), ("SE", "Sweden"), ("SG", "Singapore"), ("SI", "Slovenia"), ("SK", "Slovakia"), ("TH", "Thailand"), ("TR", "Türkiye"),
        ("TW", "Taiwan"), ("UA", "Ukraine"), ("US", "United States"), ("VN", "Vietnam"), ("ZA", "South Africa"), ("T1", "Tor network"), ("XX", "Unknown"),
    ];
    match NAMES.iter().find(|(c, _)| *c == code) {
        Some((_, n)) => format!("{n} ({code})"),
        None => code.to_string(),
    }
}

fn pct(n: i64, of: i64) -> String {
    if of <= 0 { "—".into() } else { format!("{}%", (n * 100 + of / 2) / of) }
}

/// A top for the y axis that splits into four round steps (4, 8, 20, 40, 100...).
fn nice_max(v: i64) -> i64 {
    let step = (v.max(1) + 3) / 4;
    let mag = 10i64.pow((step as f64).log10().floor() as u32);
    let step = [1, 2, 5, 10].iter().map(|m| m * mag).find(|s| *s >= step).unwrap_or(10 * mag);
    step * 4
}

/// "28 Nov" from YYYY-MM-DD.
fn short_day(d: &str) -> String {
    const M: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
    let m: usize = d.get(5..7).and_then(|m| m.parse().ok()).unwrap_or(1);
    let dd: u32 = d.get(8..10).and_then(|x| x.parse().ok()).unwrap_or(1);
    format!("{dd} {}", M[(m.clamp(1, 12)) - 1])
}

/// A line chart over days (`YYYY-MM-DD`): (name, colour, values) per series. Hovering a column
/// shows every series' value for it.
pub fn line_chart(days: &[String], series: &[(String, &str, Vec<i64>)], caption: &str) -> String {
    let xs: Vec<String> = days.iter().map(|d| short_day(d)).collect();
    line_chart_labelled(&xs, series, caption, false)
}

/// [`line_chart`] with x labels given as they're shown.
/// `running`: the values are running totals, so the legend shows the last one, not the sum.
fn line_chart_labelled(xs: &[String], series: &[(String, &str, Vec<i64>)], caption: &str, running: bool) -> String {
    let (w, h, l, r, t, b) = (900.0, 240.0, 40.0, 24.0, 10.0, 24.0);
    let n = xs.len().max(1);
    let max = nice_max(series.iter().flat_map(|s| s.2.iter().copied()).max().unwrap_or(0));
    let x = |i: usize| if n == 1 { l + (w - l - r) / 2.0 } else { l + (w - l - r) * i as f64 / (n - 1) as f64 };
    let y = |v: i64| t + (h - t - b) * (1.0 - v as f64 / max as f64);
    let mut s = format!("<svg class=\"chart\" viewBox=\"0 0 {w} {h}\" role=\"img\" aria-label=\"{}\">", esc(caption));
    for k in 0..=4 {
        let v = max * k / 4;
        s.push_str(&format!("<line class=\"g\" x1=\"{l}\" x2=\"{}\" y1=\"{:.1}\" y2=\"{:.1}\"/><text x=\"{}\" y=\"{:.1}\" text-anchor=\"end\">{v}</text>", w - r, y(v), y(v), l - 6.0, y(v) + 4.0));
    }
    let step = n.div_ceil(8).max(1);
    for (i, d) in xs.iter().enumerate() {
        // Every few days, and the last one when it doesn't crowd the one before.
        if i % step == 0 || (i == n - 1 && (n - 1) % step >= step.div_ceil(2) + 1) {
            s.push_str(&format!("<text x=\"{:.1}\" y=\"{}\" text-anchor=\"middle\">{}</text>", x(i), h - 6.0, esc(d)));
        }
    }
    for (_, colour, vals) in series {
        let pts: Vec<String> = vals.iter().enumerate().map(|(i, v)| format!("{:.1},{:.1}", x(i), y(*v))).collect();
        s.push_str(&format!("<polyline fill=\"none\" stroke=\"{colour}\" stroke-width=\"2\" stroke-linejoin=\"round\" stroke-linecap=\"round\" points=\"{}\"/>", pts.join(" ")));
        if n <= 45 {
            for (i, v) in vals.iter().enumerate() {
                s.push_str(&format!("<circle cx=\"{:.1}\" cy=\"{:.1}\" r=\"3\" fill=\"{colour}\" stroke=\"var(--bg)\" stroke-width=\"1.5\"/>", x(i), y(*v)));
            }
        }
    }
    // Hover columns, on top.
    let cw = (w - l - r) / n as f64;
    for (i, d) in xs.iter().enumerate() {
        let tip: Vec<String> = series.iter().map(|(name, _, v)| format!("{name}: {}", v.get(i).map_or("—".to_string(), |x| x.to_string()))).collect();
        s.push_str(&format!("<rect class=\"hit\" x=\"{:.1}\" y=\"{t}\" width=\"{:.1}\" height=\"{}\"><title>{}&#10;{}</title></rect>", x(i) - cw / 2.0, cw, h - t - b, esc(d), esc(&tip.join("\n")).replace('\n', "&#10;")));
    }
    s.push_str("</svg><div class=\"legend\">");
    for (name, colour, vals) in series {
        s.push_str(&format!("<span><i style=\"background:{colour}\"></i>{} <span class=\"mute\">{}</span></span>", esc(name), if running { vals.last().copied().unwrap_or(0) } else { vals.iter().sum::<i64>() }));
    }
    s.push_str("</div>");
    s
}

/// Horizontal bars with the number and share, largest first. `requests`: rank by requests rather
/// than estimated downloads (for the kinds of request, where most aren't downloads).
fn bars(dim: &str, slices: &[Slice], requests: bool) -> String {
    bars_linked(dim, slices, requests, None)
}

/// Bars whose names link somewhere (to the overview filtered to that value).
fn bars_linked(dim: &str, slices: &[Slice], requests: bool, href: Option<&dyn Fn(&str) -> String>) -> String {
    if slices.is_empty() {
        return "<p class=\"mute\">Nothing yet.</p>".into();
    }
    let val = |c: &Count| if requests { c.requests } else { c.genuine };
    let total: i64 = slices.iter().map(|s| val(&s.count)).sum();
    let max = slices.iter().map(|s| val(&s.count)).max().unwrap_or(0).max(1);
    let mut out = String::from("<div class=\"bars\">");
    for s in slices.iter().take(12) {
        let v = val(&s.count);
        let colour = if dim == "os" { os_colour(&s.key) } else { "var(--s1)" };
        let other = if requests { format!("{} estimated downloads", s.count.genuine) } else { format!("{} requests", s.count.requests) };
        let name = match href {
            Some(h) if s.key != "unknown" => format!("<a href=\"{}\">{}</a>", esc(&h(&s.key)), esc(&label(dim, &s.key))),
            _ => esc(&label(dim, &s.key)),
        };
        out.push_str(&format!(
            "<div title=\"{}: {v} ({other})\"><span>{name}</span><span><b>{v}</b> <small>{}</small></span><span class=\"track\"><i style=\"width:{:.1}%;background:{colour}\"></i></span></div>",
            esc(&label(dim, &s.key)),
            pct(v, total),
            v as f64 * 100.0 / max as f64,
        ));
    }
    if slices.len() > 12 {
        out.push_str(&format!("<p class=\"mute\" style=\"margin:0\">and {} more (see Export)</p>", slices.len() - 12));
    }
    out.push_str("</div>");
    out
}

fn sub_nav(b: &str, on: &str, q: &str) -> String {
    let link = |path: &str, name: &str| format!("<a href=\"{b}/downloads{path}{}\"{}>{name}</a>", if q.is_empty() { String::new() } else { format!("?{q}") }, if path == on { " class=\"on\"" } else { "" });
    format!("<div class=\"sub\">{}{}{}{}</div>", link("", "Overview"), link("/releases", "Releases"), link("/campaigns", "Campaigns"), link("/history", "History before tracking"))
}

fn unavailable(a: &A<'_>, e: &str) -> Resp {
    a.page("Downloads", &format!("<h1>Downloads</h1><div class=\"card\"><p><b>Download statistics aren't available.</b> {}</p><p class=\"mute\">Licensing isn't affected: it doesn't use this database. SETUP.md step 9b sets it up.</p></div>", esc(e)))
}

fn select(name: &str, dim: &str, choices: &[String], current: &Option<String>) -> String {
    let mut s = format!("<select name=\"{name}\"><option value=\"\">All</option>");
    for c in choices {
        s.push_str(&format!("<option value=\"{}\"{}>{}</option>", esc(c), if current.as_deref() == Some(c) { " selected" } else { "" }, esc(&label(dim, c).replace(" (Apple silicon and Intel)", ""))));
    }
    s.push_str("</select>");
    s
}

/// The Downloads overview.
pub async fn overview<D: Db, N: Net>(cx: &Ctx<'_, D, N>, a: &A<'_>, req: &Req) -> Result<Resp, String> {
    let f = Filter::from_query(&parse_form(&req.query), cx.now);
    match overview_body(cx, a, req, &f).await {
        Ok(body) => Ok(a.page("Downloads", &body)),
        Err(e) => Ok(unavailable(a, &e)),
    }
}

/// The downloads switch, at the top of the Downloads overview: whether people can download
/// Filescape, and (for owners) the buttons to pause downloads or turn them back on.
async fn switch_card<D: Db, N: Net>(cx: &Ctx<'_, D, N>, a: &A<'_>, msg: Option<&str>) -> String {
    let b = a.base;
    let m = msg.map(|m| format!("<p><b>{}</b></p>", esc(m))).unwrap_or_default();
    let sw = match cx.dl_switch().await {
        Ok(sw) => sw,
        Err(e) => return format!("<div class=\"card\" id=\"switch\"><b>Downloads switch</b>{m}<p class=\"mute\">Not available: {}</p></div>", esc(&e)),
    };
    let since = sw.changed_at.map(|t| format!(" since {}", esc(&crate::web::date(t)))).unwrap_or_default();
    let by = sw.actor.as_ref().map(|x| format!(" by {}", esc(x))).unwrap_or_default();
    let state = if sw.paused {
        format!("<p style=\"margin:6px 0\"><span class=\"pill bad\">Paused</span> <b>Nobody can download Filescape</b>{since}{by}. Every download link shows a “Downloads are paused” page and the website shows the message below instead of its download buttons. Copies people already have keep working.</p>")
    } else {
        format!("<p style=\"margin:6px 0\"><span class=\"pill good\">On</span> <b>Anyone can download Filescape</b>{}.</p>", if sw.changed_at.is_some() { format!(" (turned back on{since}{by})") } else { String::new() })
    };
    let form = if a.owner {
        let (button, value, cls) = if sw.paused { ("Turn downloads back on", "on", "primary") } else { ("Pause downloads", "pause", "danger") };
        let update = if sw.paused { "<button name=\"switch\" value=\"message\">Save message</button>" } else { "" };
        format!(
            "<form method=\"post\" action=\"{b}/downloads/switch\" style=\"display:grid;gap:8px;max-width:640px\">\
             <label>What visitors see while downloads are paused <span class=\"mute\">(optional, up to {max} characters)</span>\
             <textarea name=\"message\" rows=\"2\" maxlength=\"{max}\" style=\"width:100%\" placeholder=\"Filescape downloads are paused for a little while. Please check back soon.\">{}</textarea></label>\
             <div class=\"row\"><button class=\"{cls}\" name=\"switch\" value=\"{value}\">{button}</button>{update}</div></form>",
            esc(sw.message.as_deref().unwrap_or("")),
            max = dl::SWITCH_MESSAGE_MAX,
        )
    } else {
        sw.message.as_ref().filter(|_| sw.paused).map(|t| format!("<p class=\"mute\">Visitors see: {}</p>", esc(t))).unwrap_or_default()
    };
    format!(
        "<div class=\"card\" id=\"switch\"><b>Downloads switch</b>{m}{state}{form}\
         <p class=\"mute\" style=\"font-size:13px;margin:8px 0 0\">Takes effect within a minute, for every browser, including ones marked for internal testing. To check a fixed build while paused, use its versioned address on downloads.filescape.app. This switch covers every dl.filescape.app link: the website, the app's update notice and customer accounts. Someone who already has a direct downloads.filescape.app address, or uses the GitHub releases page, can still get the files.</p></div>"
    )
}

/// Pauses downloads, turns them back on, or changes the paused message (owners).
pub async fn switch_post<D: Db, N: Net>(cx: &Ctx<'_, D, N>, a: &A<'_>, form: &Form) -> Result<Resp, String> {
    let message = form.get("message");
    let r = match form.get("switch").as_str() {
        "pause" => cx.dl_set_switch(true, &message, a.actor).await.map(|_| "Downloads are paused."),
        "on" => cx.dl_set_switch(false, &message, a.actor).await.map(|_| "Downloads are on again."),
        "message" => match cx.dl_switch().await {
            Ok(sw) => cx.dl_set_switch(sw.paused, &message, a.actor).await.map(|_| "Message saved."),
            Err(e) => Err(e),
        },
        _ => Ok("Nothing changed."),
    };
    let msg = match r {
        Ok(m) => m.to_string(),
        Err(e) => format!("Not changed: {e}"),
    };
    Ok(Resp::redirect(&format!("{}/downloads?msg={}#switch", a.base, encode(&msg))))
}

async fn overview_body<D: Db, N: Net>(cx: &Ctx<'_, D, N>, a: &A<'_>, req: &Req, f: &Filter) -> Result<String, String> {
    let b = a.base;
    let card = switch_card(cx, a, req.query_param("msg").as_deref()).await;
    let o = cx.dl_overview(f).await?;
    let mut body = format!("{STYLE}<h1>Downloads</h1>{}{card}", sub_nav(b, "", &f.query()));
    let started = match &o.started {
        Some(d) => format!("Tracking started on <b>{}</b>.", esc(d)),
        None => "Nothing recorded yet: downloads are counted once the website links go through dl.filescape.app.".into(),
    };
    body.push_str(&format!(
        "<p class=\"mute\">{started} <b>Requests</b> are every recorded click on a download link. <b>Estimated downloads</b> leave out bots, link previews, browser prefetches, command-line tools, internal tests, the same request again within 30 minutes, and resumed downloads. Nobody can be identified from these, so they can't count people, and a link can't tell whether a download finished. Downloads before tracking are on <a href=\"{b}/downloads/history\">History before tracking</a>, kept apart.</p>"
    ));

    // Filters, in one row.
    let choices = |col: &'static str| cx.dl_choices(col);
    let (oss, archs, versions, channels) = (choices("os").await?, choices("arch").await?, choices("version").await?, choices("channel").await?);
    body.push_str(&format!(
        "<form method=\"get\" action=\"{b}/downloads\" class=\"card row\"><label>From<input type=\"date\" name=\"from\" value=\"{}\"></label><label>To<input type=\"date\" name=\"to\" value=\"{}\"></label>\
         <label>System{}</label><label>Architecture{}</label><label>Version{}</label><label>Channel{}</label>{}<button class=\"primary\">Show</button>\
         <span class=\"mute\" style=\"font-size:13px\">{}</span></form>",
        esc(&f.from),
        esc(&f.to),
        select("os", "os", &oss, &f.os),
        select("arch", "arch", &archs, &f.arch),
        select("version", "version", &versions, &f.version),
        select("channel", "channel", &channels, &f.channel),
        [("source", &f.source), ("country", &f.country), ("site", &f.site)]
            .iter()
            .filter_map(|(k, v)| v.as_ref().map(|v| format!("<input type=\"hidden\" name=\"{k}\" value=\"{}\">", esc(v))))
            .collect::<String>(),
        [(7, "7 days"), (30, "30 days"), (90, "90 days"), (365, "12 months")]
            .iter()
            .map(|(n, l)| format!("<a href=\"{b}/downloads?from={}&to={}\">{l}</a>", iso_day(cx.now - (n - 1) * DAY), iso_day(cx.now)))
            .collect::<Vec<_>>()
            .join(" · "),
    ));
    let narrowed: Vec<String> = [("source", "Source", &f.source), ("country", "Country", &f.country), ("ref_host", "Referring site", &f.site)]
        .iter()
        .filter_map(|(dim, name, v)| {
            let v = v.as_ref()?;
            let mut without = f.clone();
            match *dim {
                "source" => without.source = None,
                "country" => without.country = None,
                _ => without.site = None,
            }
            Some(format!("{name}: <b>{}</b> <a href=\"{b}/downloads?{}\" title=\"Show all\">✕</a>", esc(&label(dim, v)), esc(&without.query())))
        })
        .collect();
    if !narrowed.is_empty() {
        body.push_str(&format!("<p>Showing only {}</p>", narrowed.join(" &nbsp; ")));
    }

    let growth = match o.growth() {
        Some(g) if g >= 0 => format!("<small class=\"up\">↑ {g}% vs the {} days before</small>", f.days()),
        Some(g) => format!("<small class=\"down\">↓ {}% vs the {} days before</small>", -g, f.days()),
        None => format!("<small>no downloads in the {} days before</small>", f.days()),
    };
    let os = cx.dl_breakdown(f, "os").await?;
    let version = cx.dl_breakdown(f, "version").await?;
    let top = |s: &[Slice], dim: &str| s.iter().find(|x| x.key != "unknown" && x.count.genuine > 0).map(|x| format!("{} <small>{} of {}</small>", esc(&label(dim, &x.key)), x.count.genuine, s.iter().map(|y| y.count.genuine).sum::<i64>())).unwrap_or_else(|| "—".into());
    let avg = o.range.genuine as f64 / f.days() as f64;
    body.push_str(&format!(
        "<div class=\"tiles\"><div><span>Estimated downloads, {} to {}</span><b>{}</b>{growth}</div><div><span>Download requests in that range</span><b>{}</b><small>{} from the app's update notice</small></div>\
         <div><span>Daily average</span><b>{avg:.1}</b><small>estimated downloads per day</small></div><div><span>Most popular system</span><b style=\"font-size:17px\">{}</b></div><div><span>Most downloaded version</span><b style=\"font-size:17px\">{}</b></div></div>\
         <div class=\"stats\"><div><b>{}</b>today <span class=\"mute\">({} requests)</span></div><div><b>{}</b>last 7 days <span class=\"mute\">({})</span></div><div><b>{}</b>last 30 days <span class=\"mute\">({})</span></div><div><b>{}</b>all recorded <span class=\"mute\">({} requests)</span></div></div>",
        esc(&f.from),
        esc(&f.to),
        o.range.genuine,
        o.range.requests,
        o.updates,
        top(&os, "os"),
        top(&version, "version"),
        o.today.genuine,
        o.today.requests,
        o.last7.genuine,
        o.last7.requests,
        o.last30.genuine,
        o.last30.requests,
        o.all_time.genuine,
        o.all_time.requests,
    ));

    let s = cx.dl_series(f).await?;
    let rank = |k: &str| ["windows", "macos", "linux"].iter().position(|x| *x == k).unwrap_or(9);
    let mut os_series: Vec<(&String, &Vec<i64>)> = s.by_os.iter().filter(|(k, v)| rank(k) < 9 || v.iter().any(|x| *x > 0)).collect();
    os_series.sort_by_key(|(k, _)| rank(k));
    let os_series: Vec<(String, &str, Vec<i64>)> = os_series.into_iter().map(|(k, v)| (label("os", k), os_colour(k), v.clone())).collect();
    body.push_str(&format!("<h2>Estimated downloads over time</h2>{}", line_chart(&s.days, &os_series, "Estimated downloads per day by operating system")));
    let new: Vec<i64> = s.by_os.values().fold(vec![0; s.days.len()], |acc, v| acc.iter().zip(v).map(|(a, b)| a + b).collect()).iter().zip(&s.updates).map(|(t, u)| t - u).collect();
    body.push_str(&format!(
        "<h2>New downloads and updates</h2><p class=\"mute\">Updates are downloads started from the update notice inside Filescape (the app never downloads anything by itself).</p>{}",
        line_chart(&s.days, &[("New downloads".into(), "var(--s1)", new), ("From the app".into(), "var(--s4)", s.updates.clone())], "New downloads and updates per day")
    ));

    body.push_str("<div class=\"grid2\">");
    for dim in ["os", "arch", "version", "channel", "source", "campaign", "package"] {
        let slices = if dim == "os" { os.clone() } else if dim == "version" { version.clone() } else { cx.dl_breakdown(f, dim).await? };
        let title = dl::DIMENSIONS.iter().find(|(c, _)| *c == dim).map(|(_, t)| *t).unwrap_or(dim);
        let slices: Vec<Slice> = if dim == "campaign" { slices.into_iter().filter(|s| s.key != "unknown").collect() } else { slices };
        let extra = if dim == "campaign" { format!(" <a style=\"font-size:13px;font-weight:400\" href=\"{b}/downloads/campaigns\">Manage</a>") } else { String::new() };
        let link = |k: &str| {
            let mut g = f.clone();
            g.source = Some(k.to_string());
            format!("{b}/downloads?{}", g.query())
        };
        let href: Option<&dyn Fn(&str) -> String> = if dim == "source" { Some(&link) } else { None };
        body.push_str(&format!("<div><h3>By {}{extra}</h3>{}</div>", title.to_lowercase(), bars_linked(dim, &slices, false, href)));
    }
    let kinds = cx.dl_breakdown(f, "kind").await?;
    body.push_str(&format!("<div><h3>All requests, by kind</h3><p class=\"mute\" style=\"margin:0 0 8px;font-size:13px\">Counted by requests, so you can see what was left out.</p>{}</div></div>", bars("kind", &kinds, true)));
    body.push_str(&where_from(cx, b, f).await);

    // Licensing and sales over the same range.
    let c = cx.dl_commercial(f).await?;
    let ratio = if o.range.genuine > 0 && c.purchases > 0 { format!("{:.1}%", c.purchases as f64 * 100.0 / o.range.genuine as f64) } else { "—".into() };
    body.push_str(&format!(
        "<h2>Downloads and sales, {} to {}</h2><p class=\"mute\">From the licence database, counted separately. No download is linked to any customer, so the ratio is only total purchases divided by total estimated downloads in the range (not a funnel; filters other than dates don't apply to sales).</p>\
         <div class=\"stats\"><div><b>{}</b>estimated downloads</div><div><b>{}</b>Pro purchases <span class=\"mute\">(refunds left out)</span></div><div><b>—</b>Enterprise purchases <span class=\"mute\">(not on sale yet)</span></div>\
         <div><b>{}</b>Pro activations</div><div><b>{}</b>evaluation (temporary licence) activations</div><div><b>{}</b>maintenance renewals</div><div><b style=\"font-size:17px\">{}</b>revenue <span class=\"mute\">(purchases and renewals, per currency)</span></div>\
         <div><b>{ratio}</b>purchases per download <span class=\"est\">estimate</span></div></div>\
         <p class=\"mute\" style=\"font-size:13px\">The 15-day trial runs inside the app without contacting the server, so trial starts can't be counted.</p>",
        esc(&f.from),
        esc(&f.to),
        o.range.genuine,
        c.purchases,
        c.pro_activations,
        c.evaluation_activations,
        c.renewals,
        esc(&money_text(&c.money)),
    ));

    // Monthly summary.
    let months = cx.dl_months(12).await?;
    if !months.is_empty() {
        body.push_str("<h2>Monthly summary</h2><div class=\"scroll\"><table><tr><th>Month</th><th>Estimated downloads</th><th>Requests</th><th>From the app</th><th>Pro purchases</th><th>Renewals</th><th>Revenue</th><th>Purchases per download <span class=\"est\">estimate</span></th></tr>");
        for m in &months {
            body.push_str(&format!(
                "<tr><td>{}</td><td>{}</td><td>{}</td><td>{}</td><td>{}</td><td>{}</td><td>{}</td><td>{}</td></tr>",
                esc(&m.month),
                m.downloads.genuine,
                m.downloads.requests,
                m.updates,
                m.purchases,
                m.renewals,
                esc(&money_text(&m.money)),
                if m.downloads.genuine > 0 && m.purchases > 0 { format!("{:.1}%", m.purchases as f64 * 100.0 / m.downloads.genuine as f64) } else { "—".into() },
            ));
        }
        body.push_str("</table></div>");
    }

    // Export.
    let q = f.query();
    body.push_str(&format!(
        "<h2>Export</h2><p>With the filters above: {}</p>",
        ["day", "week", "month"]
            .iter()
            .map(|g| format!("{g}ly <a href=\"{b}/downloads/export?{q}&group={g}&format=csv\">CSV</a> · <a href=\"{b}/downloads/export?{q}&group={g}&format=json\">JSON</a>").replace("dayly", "daily"))
            .collect::<Vec<_>>()
            .join(" &nbsp;|&nbsp; ")
    ));

    // This browser.
    let internal = req.header("cookie").is_some_and(|c| c.split(';').any(|p| p.trim() == "fs_internal=1"));
    body.push_str(&format!(
        "<h2>Your own downloads</h2><form method=\"post\" action=\"{b}/downloads/internal\" class=\"card row\"><span>{}</span><button name=\"internal\" value=\"{}\">{}</button></form>",
        if internal { "Downloads from this browser are counted as <b>internal testing</b>, not as real downloads." } else { "Downloads from this browser count like anyone else's." },
        if internal { "0" } else { "1" },
        if internal { "Count them normally again" } else { "Mark this browser as internal" },
    ));
    Ok(body)
}

/// Countries, referring sites and pages. Left out (with a note) until migration 0002 is applied.
async fn where_from<D: Db, N: Net>(cx: &Ctx<'_, D, N>, b: &str, f: &Filter) -> String {
    let (Ok(countries), Ok(sites), Ok(pages), Ok(by_source)) =
        (cx.dl_breakdown(f, "country").await, cx.dl_breakdown(f, "ref_host").await, cx.dl_pages(f, 25).await, cx.dl_source_countries(f).await)
    else {
        return "<h2>Where downloads come from</h2><p class=\"mute\">Countries and referring sites appear once the downloads database has migration 0002 (see SETUP.md, step 9b).</p>".into();
    };
    let mut out = String::from(
        "<h2>Where downloads come from</h2><p class=\"mute\">Countries are the ones Cloudflare gives each request; no address is kept. Referring sites come from the browser, and most sites only send their name, not the page, so a page list is only for sites that send it. For a particular post, a <a href=\"",
    );
    out.push_str(&format!(
        "{b}/downloads/campaigns\">campaign link</a> is the reliable way. Click a name to see everything else for it. Recorded from 29 November 2026.</p><div class=\"grid2\">"
    ));
    let country_link = |k: &str| {
        let mut g = f.clone();
        g.country = Some(k.to_string());
        format!("{b}/downloads?{}", g.query())
    };
    let site_link = |k: &str| {
        let mut g = f.clone();
        g.site = Some(k.to_string());
        format!("{b}/downloads?{}", g.query())
    };
    let countries: Vec<Slice> = countries.into_iter().filter(|s| s.key != "unknown").collect();
    let sites: Vec<Slice> = sites.into_iter().filter(|s| s.key != "unknown").collect();
    out.push_str(&format!("<div><h3>By country</h3>{}</div>", bars_linked("country", &countries, false, Some(&country_link))));
    out.push_str(&format!("<div><h3>By referring site</h3>{}</div></div>", bars_linked("ref_host", &sites, false, Some(&site_link))));

    out.push_str("<h3>Pages on other sites that sent downloads</h3>");
    if pages.is_empty() {
        out.push_str("<p class=\"mute\">None yet with a page.</p>");
    } else {
        out.push_str("<div class=\"scroll\"><table><tr><th>Page</th><th>Estimated downloads</th><th>Requests</th></tr>");
        for (host, path, c) in &pages {
            let url = format!("https://{host}{path}");
            out.push_str(&format!(
                "<tr><td><a href=\"{}\" rel=\"noreferrer noopener\" target=\"_blank\">{}</a></td><td>{}</td><td>{}</td></tr>",
                esc(&url),
                esc(&format!("{host}{path}")),
                c.genuine,
                c.requests
            ));
        }
        out.push_str("</table></div>");
    }

    // Top three countries for each source (and each referring site).
    let mut groups: Vec<(String, i64, Vec<(String, Count)>)> = Vec::new();
    for (k, country, c) in by_source {
        match groups.iter_mut().find(|(g, _, _)| *g == k) {
            Some((_, total, list)) => {
                *total += c.genuine;
                list.push((country, c));
            }
            None => groups.push((k, c.genuine, vec![(country, c)])),
        }
    }
    groups.sort_by(|a, b| b.1.cmp(&a.1));
    if !groups.is_empty() {
        out.push_str("<h3>Countries by source</h3><div class=\"scroll\"><table><tr><th>Source</th><th>Estimated downloads</th><th>Top countries</th></tr>");
        for (k, total, list) in groups.iter().take(15) {
            let name = if ["website", "app", "account", "docs", "direct", "referral"].contains(&k.as_str()) { label("source", k) } else { k.clone() };
            let top: Vec<String> = list.iter().filter(|(_, c)| c.genuine > 0).take(3).map(|(country, c)| format!("{} {}", esc(&label("country", country)), c.genuine)).collect();
            out.push_str(&format!("<tr><td>{}</td><td>{total}</td><td>{}</td></tr>", esc(&name), if top.is_empty() { "—".into() } else { top.join(" · ") }));
        }
        out.push_str("</table></div>");
    }
    out
}

/// CSV or JSON of the filtered statistics.
pub async fn export<D: Db, N: Net>(cx: &Ctx<'_, D, N>, a: &A<'_>, req: &Req) -> Result<Resp, String> {
    let q = parse_form(&req.query);
    let f = Filter::from_query(&q, cx.now);
    let get = |k: &str| q.iter().find(|(x, _)| x == k).map(|(_, v)| v.as_str()).unwrap_or("");
    let group = match get("group") {
        g @ ("week" | "month") => g,
        _ => "day",
    };
    let rows = match cx.dl_export(&f, group).await {
        Ok(r) => r,
        Err(e) => return Ok(unavailable(a, &e)),
    };
    const COLS: [&str; 14] = ["period", "os", "arch", "package", "version", "channel", "source", "campaign", "kind", "country", "ref_host", "ref_path", "requests", "estimated_downloads"];
    let name = format!("filescape-downloads-{group}-{}-to-{}", f.from, f.to);
    let mut r = if get("format") == "json" {
        let out = serde_json::json!({
            "from": f.from, "to": f.to, "group": group,
            "filters": { "os": f.os, "arch": f.arch, "version": f.version, "channel": f.channel, "source": f.source, "country": f.country, "site": f.site },
            "note": "requests: recorded download link requests. estimated_downloads: from a browser or the app, not repeated within 30 minutes, not resumed. Anonymous; not unique people.",
            "rows": rows,
        });
        let mut r = Resp::new(200, "application/json", serde_json::to_string_pretty(&out).unwrap());
        r.headers.push(("content-disposition".into(), format!("attachment; filename=\"{name}.json\"")));
        r
    } else {
        let mut out = COLS.join(",");
        out.push_str("\r\n");
        for row in &rows {
            let line: Vec<String> = COLS.iter().map(|c| csv_field(&crate::db::text(row, c).unwrap_or_default())).collect();
            out.push_str(&line.join(","));
            out.push_str("\r\n");
        }
        let mut r = Resp::new(200, "text/csv; charset=utf-8", out);
        r.headers.push(("content-disposition".into(), format!("attachment; filename=\"{name}.csv\"")));
        r
    };
    r.headers.push(("x-content-type-options".into(), "nosniff".into()));
    Ok(r)
}

/// Release performance and comparison.
pub async fn releases<D: Db, N: Net>(cx: &Ctx<'_, D, N>, a: &A<'_>, req: &Req) -> Result<Resp, String> {
    match releases_body(cx, a, req).await {
        Ok(body) => Ok(a.page("Release downloads", &body)),
        Err(e) => Ok(unavailable(a, &e)),
    }
}

async fn releases_body<D: Db, N: Net>(cx: &Ctx<'_, D, N>, a: &A<'_>, req: &Req) -> Result<String, String> {
    let b = a.base;
    let rs = cx.dl_releases().await?;
    let mut body = format!(
        "{STYLE}<h1>Downloads by release</h1>{}<p class=\"mute\">Estimated downloads per version. Links to <span class=\"mono\">latest</span> count towards the announced version only when the file in R2 is the same as that version's own copy. The first 24 hours and 7 days start from the release date, or from the first download of that version if later (releases are often announced after their build date).</p>",
        sub_nav(b, "/releases", "")
    );
    if rs.is_empty() {
        body.push_str("<p class=\"mute\">No releases or downloads yet.</p>");
        return Ok(body);
    }
    body.push_str("<div class=\"scroll\"><table><tr><th>Version</th><th>Release date</th><th>Estimated downloads</th><th>First 24 hours</th><th>First 7 days</th><th>Systems</th><th>Architectures</th></tr>");
    let split = |s: &[Slice], dim: &str| if s.is_empty() { "—".to_string() } else { s.iter().map(|x| format!("{} {}", esc(&label(dim, &x.key)), x.count.genuine)).collect::<Vec<_>>().join(" · ") };
    for r in &rs {
        body.push_str(&format!(
            "<tr><td><b>{}</b></td><td>{}</td><td>{} <span class=\"mute\">({} requests)</span></td><td>{}</td><td>{}</td><td style=\"font-size:13px\">{}</td><td style=\"font-size:13px\">{}</td></tr>",
            esc(&r.version),
            if r.released_at > 0 { day(r.released_at) } else { "—".into() },
            r.total.genuine,
            r.total.requests,
            r.first_day,
            r.first_week,
            split(&r.by_os, "os"),
            split(&r.by_arch, "arch"),
        ));
    }
    body.push_str("</table></div>");

    // Compare.
    let q = parse_form(&req.query);
    let pick = |k: &str, default: usize| q.iter().find(|(x, _)| x == k).map(|(_, v)| v.clone()).filter(|v| rs.iter().any(|r| &r.version == v)).unwrap_or_else(|| rs.get(default).or(rs.first()).map(|r| r.version.clone()).unwrap_or_default());
    let (va, vb) = (pick("a", 0), pick("b", 1));
    let days: i64 = q.iter().find(|(x, _)| x == "days").and_then(|(_, v)| v.parse().ok()).filter(|d| [7, 14, 30, 90].contains(d)).unwrap_or(30);
    let opts = |cur: &str| rs.iter().map(|r| format!("<option{}>{}</option>", if r.version == cur { " selected" } else { "" }, esc(&r.version))).collect::<String>();
    body.push_str(&format!(
        "<h2>Compare releases</h2><form method=\"get\" action=\"{b}/downloads/releases\" class=\"card row\"><label>Release<select name=\"a\">{}</select></label><label>with<select name=\"b\">{}</select></label><label>Over<select name=\"days\">{}</select></label><button class=\"primary\">Compare</button></form>",
        opts(&va),
        opts(&vb),
        [7, 14, 30, 90].iter().map(|d| format!("<option value=\"{d}\"{}>{d} days</option>", if *d == days { " selected" } else { "" })).collect::<String>(),
    ));
    let ra = rs.iter().find(|r| r.version == va).unwrap();
    let rb = rs.iter().find(|r| r.version == vb).unwrap();
    let xs: Vec<String> = (0..days).map(|d| format!("Day {}", d + 1)).collect();
    let mut series = vec![(format!("{va}"), "var(--s1)", cx.dl_release_curve(ra, days).await?)];
    if vb != va {
        series.push((format!("{vb}"), "var(--s2)", cx.dl_release_curve(rb, days).await?));
    }
    body.push_str("<p class=\"mute\">Estimated downloads added up, day by day from each release's start.</p>");
    body.push_str(&line_chart_labelled(&xs, &series, "Estimated downloads since release, added up", true));
    Ok(body)
}

/// Campaigns: create, list with counts and links, archive.
pub async fn campaigns<D: Db, N: Net>(cx: &Ctx<'_, D, N>, a: &A<'_>, msg: Option<&str>, draft: Option<&Form>) -> Result<Resp, String> {
    let b = a.base;
    let list = match cx.dl_campaigns().await {
        Ok(l) => l,
        Err(e) => return Ok(unavailable(a, &e)),
    };
    let m = msg.map(|m| format!("<div class=\"card\">{}</div>", esc(m))).unwrap_or_default();
    let v = |k: &str| esc(&draft.map(|f| f.get(k)).unwrap_or_default());
    let channel_opts: String = dl::CHANNELS.iter().map(|(c, l)| format!("<option value=\"{c}\"{}>{l}</option>", if draft.map(|f| f.get("channel")).as_deref() == Some(*c) { " selected" } else { "" })).collect();
    let mut body = format!(
        "{STYLE}<h1>Campaigns</h1>{}{m}<p class=\"mute\">Give each place you post a link its own identifier, and use the links it gets below. Only identifiers set up here are kept; anything else in a link is ignored, so nothing about the visitor or where they came from is recorded beyond the campaign.</p>",
        sub_nav(b, "/campaigns", "")
    );
    if a.owner {
        body.push_str(&format!(
            "<form method=\"post\" action=\"{b}/downloads/campaigns\" class=\"card\" style=\"display:grid;gap:10px;max-width:640px\">\
             <div class=\"row\"><label>Identifier<input name=\"id\" required pattern=\"[a-z0-9][a-z0-9\\-]{{0,39}}\" placeholder=\"reddit-launch\" value=\"{}\"></label><label>Name<input name=\"label\" required maxlength=\"100\" placeholder=\"Launch post on r/macapps\" value=\"{}\"></label><label>Where<select name=\"channel\">{channel_opts}</select></label></div>\
             <label>Note <span class=\"mute\">(optional)</span><input name=\"note\" maxlength=\"500\" value=\"{}\" style=\"width:100%\"></label><div><button class=\"primary\" name=\"add\" value=\"1\">Create campaign</button></div></form>",
            v("id"),
            v("label"),
            v("note"),
        ));
    }
    if list.is_empty() {
        body.push_str("<p class=\"mute\">No campaigns yet.</p>");
    }
    for c in &list {
        let ch = dl::CHANNELS.iter().find(|(k, _)| *k == c.channel).map(|(_, l)| *l).unwrap_or("Other");
        let links: String = dl::FILES.iter().map(|(file, name)| format!("<tr><td>{name}</td><td class=\"mono\" style=\"font-size:13px\">https://dl.filescape.app/{file}?c={}</td></tr>", esc(&c.id))).collect();
        let toggle = if a.owner {
            format!(
                "<form method=\"post\" action=\"{b}/downloads/campaigns\" style=\"display:inline\"><input type=\"hidden\" name=\"id\" value=\"{}\"><button name=\"{}\" value=\"1\">{}</button></form>",
                esc(&c.id),
                if c.archived_at.is_some() { "restore" } else { "archive" },
                if c.archived_at.is_some() { "Count it again" } else { "Stop counting" }
            )
        } else {
            String::new()
        };
        body.push_str(&format!(
            "<div class=\"card\"><div class=\"row\" style=\"justify-content:space-between\"><div><b>{}</b> <span class=\"mono mute\">{}</span> <span class=\"pill\">{ch}</span>{}</div>{toggle}</div>\
             <p style=\"margin:6px 0\"><b>{}</b> estimated downloads <span class=\"mute\">({} requests) · created {}</span>{}</p>\
             <details><summary>Links</summary><table><tr><td>Website (people choose their system)</td><td class=\"mono\" style=\"font-size:13px\">https://filescape.app/?c={}#download</td></tr>{links}</table></details></div>",
            esc(&c.label),
            esc(&c.id),
            if c.archived_at.is_some() { " <span class=\"pill\">Not counted</span>" } else { "" },
            c.count.genuine,
            c.count.requests,
            day(c.created_at),
            c.note.as_ref().map(|n| format!("<br><span class=\"mute\">{}</span>", esc(n))).unwrap_or_default(),
            esc(&c.id),
        ));
    }
    Ok(a.page("Campaigns", &body))
}

pub async fn campaigns_post<D: Db, N: Net>(cx: &Ctx<'_, D, N>, a: &A<'_>, form: &Form) -> Result<Resp, String> {
    let id = form.get("id").to_ascii_lowercase();
    let r = if form.has("archive") || form.has("restore") {
        cx.dl_archive_campaign(&id, form.has("archive")).await.map(|ok| {
            if !ok {
                format!("There's no campaign {id}.")
            } else if form.has("archive") {
                format!("{id} is no longer counted. Its links still download Filescape.")
            } else {
                format!("{id} is counted again.")
            }
        })
    } else {
        match cx.dl_add_campaign(&id, &form.get("label"), &form.get("channel"), &form.get("note"), a.actor).await {
            Ok(Ok(())) => Ok(format!("Campaign {id} created. Its links are below.")),
            Ok(Err(e)) => return campaigns(cx, a, Some(&format!("Not created: {e}")), Some(form)).await,
            Err(e) => Err(e),
        }
    };
    match r {
        Ok(msg) => Ok(Resp::redirect(&format!("{}/downloads/campaigns?msg={}", a.base, encode(&msg)))),
        Err(e) => Ok(unavailable(a, &e)),
    }
}

/// Estimated history from Cloudflare's R2 analytics.
pub async fn history<D: Db, N: Net>(cx: &Ctx<'_, D, N>, a: &A<'_>, msg: Option<&str>) -> Result<Resp, String> {
    let b = a.base;
    let rows = match cx.dl_history().await {
        Ok(r) => r,
        Err(e) => return Ok(unavailable(a, &e)),
    };
    let started = cx.dl_overview(&Filter::from_query(&[], cx.now)).await.ok().and_then(|o| o.started);
    let m = msg.map(|m| format!("<div class=\"card\">{}</div>", esc(m))).unwrap_or_default();
    let mut body = format!(
        "{STYLE}<h1>History before tracking <span class=\"est\">estimates</span></h1>{}{m}\
         <p class=\"mute\">Before dl.filescape.app, downloads went straight to R2, so only Cloudflare's own count of reads of each file exists. These are <b>estimates</b>: Cloudflare samples them, a browser can read a file more than once, and bots are included. Only whole-file reads (status 200) are counted. They're kept here, apart from the recorded downloads, and never added to them. {}</p>\
         <p class=\"mute\">Cloudflare keeps 31 days, so import before older days are gone. With <span class=\"mono\">CF_ACCOUNT_ID</span> and <span class=\"mono\">CF_ANALYTICS_TOKEN</span> set, the daily 09:00 UTC run imports them by itself.</p>",
        sub_nav(b, "/history", ""),
        match &started {
            Some(d) => format!("Structured tracking started on <b>{}</b>; days from then on are also in the recorded downloads.", esc(d)),
            None => "Structured tracking hasn't recorded anything yet.".into(),
        }
    );
    if a.owner {
        body.push_str(&format!(
            "<form method=\"post\" action=\"{b}/downloads/history\" class=\"card\" style=\"display:grid;gap:10px\"><div class=\"row\"><button class=\"primary\" name=\"import\" value=\"1\"{}>Import the last 31 days from Cloudflare</button><span class=\"mute\">{}</span></div>\
             <details><summary>Or paste an answer from the GraphQL API</summary><p class=\"mute\">If you'd rather not give the Worker a token: run the command in SETUP.md step 9b and paste what it prints.</p><textarea name=\"json\" rows=\"6\" style=\"width:100%\" class=\"mono\"></textarea><div><button name=\"paste\" value=\"1\">Import pasted answer</button></div></details></form>",
            if cx.cfg.analytics.is_none() { " disabled" } else { "" },
            if cx.cfg.analytics.is_none() { "Not set up yet: add the CF_ACCOUNT_ID and CF_ANALYTICS_TOKEN secrets to the licence Worker (SETUP.md step 9b), then reload this page." } else { "" },
        ));
    }
    if rows.is_empty() {
        body.push_str("<p class=\"mute\">Nothing imported yet.</p>");
        return Ok(a.page("Download history", &body));
    }
    // Per day, per platform (latest/ and versioned copies together).
    let mut days: std::collections::BTreeMap<String, [i64; 4]> = Default::default();
    let mut objects: std::collections::BTreeMap<String, i64> = Default::default();
    for r in &rows {
        let file = r.object.split_once('/').map(|x| x.1).unwrap_or("");
        let i = if file.starts_with("windows") { 0 } else if file == "macos" { 1 } else if file.starts_with("linux") { 2 } else { 3 };
        days.entry(r.day.clone()).or_default()[i] += r.requests;
        *objects.entry(r.object.clone()).or_default() += r.requests;
    }
    let xs: Vec<String> = days.keys().cloned().collect();
    let col = |i: usize| days.values().map(|v| v[i]).collect::<Vec<_>>();
    let total: i64 = objects.values().sum();
    body.push_str(&format!(
        "<div class=\"stats\"><div><b>{total}</b>estimated whole-file downloads <span class=\"est\">estimate</span></div><div><b>{}</b>to <b>{}</b><span class=\"mute\"> days imported</span></div></div><h2>Per day <span class=\"est\">estimate</span></h2>{}",
        esc(xs.first().map(String::as_str).unwrap_or("")),
        esc(xs.last().map(String::as_str).unwrap_or("")),
        line_chart(&xs, &[("Windows".into(), "var(--s1)", col(0)), ("macOS".into(), "var(--s2)", col(1)), ("Linux".into(), "var(--s3)", col(2))], "Estimated downloads per day from R2 analytics"),
    ));
    body.push_str("<h2>Per file</h2><div class=\"scroll\"><table><tr><th>R2 file</th><th>Reads</th></tr>");
    let mut objs: Vec<_> = objects.into_iter().collect();
    objs.sort_by(|a, b| b.1.cmp(&a.1));
    for (o, n) in objs {
        body.push_str(&format!("<tr><td class=\"mono\">{}</td><td>{n}</td></tr>", esc(&o)));
    }
    body.push_str("</table></div>");
    Ok(a.page("Download history", &body))
}

pub async fn history_post<D: Db, N: Net>(cx: &Ctx<'_, D, N>, a: &A<'_>, form: &Form) -> Result<Resp, String> {
    let r = if form.has("paste") {
        match dl::parse_r2_analytics(&form.get("json")) {
            Ok(days) => cx.dl_save_history(&days).await,
            Err(e) => Err(e),
        }
    } else {
        cx.import_history().await
    };
    let msg = match r {
        Ok(n) => format!("Imported {n} file-days of estimates."),
        Err(e) => format!("Not imported: {e}"),
    };
    Ok(Resp::redirect(&format!("{}/downloads/history?msg={}", a.base, encode(&msg))))
}

/// Marks this browser's downloads as internal testing (a cookie on .filescape.app that only the
/// downloads Worker reads), or stops.
pub fn internal<D: Db, N: Net>(cx: &Ctx<'_, D, N>, a: &A<'_>, form: &Form) -> Resp {
    let on = form.get("internal") == "1";
    let domain = if cx.cfg.dev { String::new() } else { format!("; Domain={}", cx.cfg.hosts.site) };
    let cookie = if on { format!("fs_internal=1; Path=/; Max-Age=31536000; Secure; SameSite=Lax{domain}") } else { format!("fs_internal=; Path=/; Max-Age=0; Secure; SameSite=Lax{domain}") };
    let mut r = Resp::redirect(&format!("{}/downloads", a.base));
    r.headers.push(("set-cookie".into(), cookie));
    r
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn charts_draw_every_series_with_hover_text() {
        let xs = vec!["2026-11-27".to_string(), "2026-11-28".into(), "2026-11-29".into()];
        let svg = line_chart(&xs, &[("Windows".into(), "var(--s1)", vec![1, 5, 3]), ("macOS".into(), "var(--s2)", vec![0, 2, 7])], "test");
        assert_eq!(svg.matches("<polyline").count(), 2);
        assert!(svg.contains("<title>28 Nov&#10;Windows: 5&#10;macOS: 2</title>"), "{svg}");
        assert!(svg.contains("Windows <span class=\"mute\">9</span>"));
        assert_eq!(nice_max(7), 8);
        assert_eq!(nice_max(9), 20);
        assert_eq!(nice_max(130), 200);
        assert_eq!(nice_max(0), 4);
        let d = line_chart_labelled(&["Day 1".into(), "Day 2".into()], &[("0.3.0".into(), "var(--s1)", vec![3, 4])], "t", true);
        assert!(d.contains(">Day 2<") && d.contains("0.3.0 <span class=\"mute\">4</span>"), "{d}");
    }

    #[test]
    fn labels_and_shares() {
        assert_eq!(label("os", "macos"), "macOS");
        assert_eq!(label("package", "appimage"), "AppImage");
        assert_eq!(label("version", "0.3.0"), "0.3.0");
        assert_eq!(pct(1, 3), "33%");
        assert_eq!(pct(1, 0), "—");
    }
}
