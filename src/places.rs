use crate::{config::Level, pool::Worker};

// ISO 3166 alpha-2 codes by continent. Russia and Turkey count as Europe,
// and the Caucasus and Cyprus as Asia. Antarctica is its own continent.
const CONTINENTS: [(&str, &str); 7] = [
    (
        "Africa",
        "ao bf bi bj bw cd cf cg ci cm cv dj dz eg eh er et ga gh gm gn gq gw ke km lr ls ly ma \
         mg ml mr mu mw mz na ne ng re rw sc sd sh sl sn so ss st sz td tg tn tz ug yt za zm zw",
    ),
    ("Antarctica", "aq bv gs hm tf"),
    (
        "Asia",
        "ae af am az bd bh bn bt cc cn cx cy ge hk id il in io iq ir jo jp kg kh kp kr kw kz la lb \
         lk mm mn mo mv my np om ph pk ps qa sa sg sy th tj tl tm tw uz vn ye",
    ),
    (
        "Europe",
        "ad al at ax ba be bg by ch cz de dk ee es fi fo fr gb gg gi gr hr hu ie im is it je li lt \
         lu lv mc md me mk mt nl no pl pt ro rs ru se si sj sk sm tr ua uk va xk",
    ),
    (
        "North America",
        "ag ai aw bb bl bm bq bs bz ca cr cu cw dm do gd gl gp gt hn ht jm kn ky lc mf mq ms mx ni \
         pa pm pr sv sx tc tt um us vc vg vi",
    ),
    (
        "Oceania",
        "as au ck fj fm gu ki mh mp nc nf nr nu nz pf pg pn pw sb tk to tv vu wf ws",
    ),
    ("South America", "ar bo br cl co ec fk gf gy pe py sr uy ve"),
];

// The continent of a two-letter country code, in any case.
pub fn continent(country: &str) -> Option<&'static str> {
    let code = country.to_ascii_lowercase();
    CONTINENTS
        .iter()
        .find(|(_, codes)| code.len() == 2 && codes.split_whitespace().any(|c| c == code))
        .map(|(name, _)| *name)
}

// Where an exit is at one level, or None when its profile does not say.
pub fn place(w: &Worker, level: Level) -> Option<String> {
    let country = w.country.trim().to_ascii_lowercase();
    match level {
        Level::City => {
            let city = w.city.trim().to_lowercase();
            (!city.is_empty()).then(|| format!("{country}/{city}"))
        }
        Level::Country => (!country.is_empty()).then_some(country),
        Level::Continent => continent(&country).map(str::to_owned),
    }
}

// Whether two exits are known to be apart at this level. Exits in different
// countries are in different cities too, so coarser levels count as well.
pub fn apart(a: &Worker, b: &Worker, level: Level) -> bool {
    [Level::City, Level::Country, Level::Continent]
        .into_iter()
        .filter(|l| *l >= level)
        .any(|l| matches!((place(a, l), place(b, l)), (Some(x), Some(y)) if x != y))
}
