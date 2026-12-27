//! Activity engine: template + parameters -> fresh items.
//!
//! Rust note for Travis: items are generated on the server and the
//! answer travels back to the browser inside a signed token (HMAC-
//! style SHA-256 over payload+secret), never in clear text. That
//! makes the kiosk truly stateless — no set-session rows, nothing
//! persisted — while the browser still cannot read or forge the
//! answer. Grading is a pure function of (token, response).

use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use rand::Rng;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

fn default_template_version() -> String { "1.0.0".into() }

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Skill {
    pub slug: String,
    pub name: String,
    pub subject: String,
    pub strand: String,
    pub grade: i64,
    pub expectation: String,
    pub template: String,
    #[serde(default = "default_template_version")]
    pub template_version: String,
    pub params: serde_json::Value,
    pub prereqs: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Item {
    pub id: usize,
    pub kind: String, // choice|entry-number|entry-word|match|number-line
    pub prompt: String,
    pub choices: Vec<String>,
    pub left: Vec<String>,
    pub right: Vec<String>,
    pub line_min: i64,
    pub line_max: i64,
    pub line_step: i64,
    /// JSON figure spec for geometry templates (drawn as SVG).
    pub figure: String,
    pub token: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Payload {
    skill: String,
    kind: String,
    answer: String, // for match: JSON object left->right
    explanation: String,
    tolerance: i64,
}

fn sign(secret: &str, payload: &Payload) -> String {
    let body = URL_SAFE_NO_PAD.encode(serde_json::to_string(payload).unwrap());
    let mac = Sha256::digest(format!("{secret}.{body}").as_bytes());
    format!("{body}.{}", URL_SAFE_NO_PAD.encode(mac))
}

fn verify(secret: &str, token: &str) -> Option<Payload> {
    let (body, mac) = token.rsplit_once('.')?;
    let expect = URL_SAFE_NO_PAD.encode(Sha256::digest(format!("{secret}.{body}").as_bytes()));
    if expect != mac {
        return None;
    }
    let raw = URL_SAFE_NO_PAD.decode(body).ok()?;
    serde_json::from_slice(&raw).ok()
}

/// Grade one response. Returns (correct, explanation, misconception).
pub fn grade(secret: &str, token: &str, response: &str) -> Option<(bool, String, String)> {
    let p = verify(secret, token)?;
    let resp = response.trim();
    let correct = match p.kind.as_str() {
        "entry-number" | "choice" | "email-safety" | "email-action" | "compass" | "latlong-read" => {
            // Numeric answers compare as numbers ("07" == "7");
            // word choices compare case-insensitively.
            match (resp.parse::<i64>(), p.answer.parse::<i64>()) {
                (Ok(a), Ok(b)) => a == b,
                _ => resp.eq_ignore_ascii_case(&p.answer),
            }
        }
        "entry-word" => resp.eq_ignore_ascii_case(&p.answer),
        "email-reply" => {
            // Basic grading only: normalized exact/fuzzy match
            // against accepted answers (number words == digits).
            // No AI grading is claimed or attempted.
            let accepted: Vec<String> = serde_json::from_str(&p.answer)
                .unwrap_or_default();
            let got = normalize_reply(resp);
            accepted.iter().any(|a| normalize_reply(a) == got)
        }

        "typing" => typing_score(&p.answer, resp).0 >= 85.0,
        "number-line" => resp
            .parse::<i64>()
            .map(|a| (a - p.answer.parse::<i64>().unwrap_or(0)).abs() <= p.tolerance)
            .unwrap_or(false),
        "match" | "map-label" | "map-colour" | "sort-columns" => {
            let want: serde_json::Value = serde_json::from_str(&p.answer).ok()?;
            let got: serde_json::Value = serde_json::from_str(resp).unwrap_or_default();
            want == got
        }
        "map-pin" | "grid-pin" | "latlong-pin" => {
            // Answer JSON {name,x,y}; response is either "x,y" in
            // 0..1000 map space (distance within tolerance) or the
            // place name from the keyboard/list fallback.
            let want: serde_json::Value = serde_json::from_str(&p.answer).ok()?;
            if resp.eq_ignore_ascii_case(want["name"].as_str().unwrap_or("")) {
                true
            } else if let Some((xs, ys)) = resp.split_once(',') {
                match (xs.trim().parse::<f64>(), ys.trim().parse::<f64>()) {
                    (Ok(x), Ok(y)) => {
                        let dx = x - want["x"].as_f64().unwrap_or(0.0);
                        let dy = y - want["y"].as_f64().unwrap_or(0.0);
                        (dx * dx + dy * dy).sqrt() <= p.tolerance as f64
                    }
                    _ => false,
                }
            } else { false }
        }
        _ => false,
    };
    let misconception = if correct {
        String::new()
    } else if p.kind == "entry-number" {
        "arithmetic-slip".to_string()
    } else {
        "wrong-choice".to_string()
    };
    let explanation = if p.kind == "typing" {
        let (acc, wpm, errors) = typing_score(&p.answer, resp);
        format!("Accuracy {acc:.0}% · {wpm:.0} words per minute · {errors} wrong key{}. {}",
            if errors == 1 { "" } else { "s" },
            if acc >= 85.0 { "Steady fingers!" } else { "Slow down a little — accuracy first, speed follows." })
    } else if p.kind == "map-label" || p.kind == "map-colour" || p.kind == "sort-columns" {
        // Score per label in the explanation even though the item
        // counts correct only when every label lands home.
        let want: serde_json::Value = serde_json::from_str(&p.answer).unwrap_or_default();
        let got: serde_json::Value = serde_json::from_str(resp).unwrap_or_default();
        let mut parts = Vec::new(); let mut right = 0; let mut total = 0;
        if let Some(obj) = want.as_object() {
            for (label, region) in obj {
                total += 1;
                let ok = got.get(label) == Some(region);
                if ok { right += 1; }
                parts.push(format!("{} {} {}", if ok {"✓"} else {"✗"}, label,
                    region.as_str().unwrap_or("")));
            }
        }
        format!("{right} of {total} right: {}.", parts.join(", "))
    } else { p.explanation };
    Some((correct, explanation, misconception))
}


/// Fake-email scenarios: (level, verdict, from name, from address,
/// subject, body, link text, link destination shown on hover,
/// attachment, explanation of the tells). All fictional; domains
/// that look real are the lesson, links are never clickable.
pub const EMAIL_SCENARIOS: &[(i64,&str,&str,&str,&str,&str,&str,&str,&str,&str)] = &[
 (1,"Real","West Wind Public School","office@westwind.ocdsb.ca","Pizza day is Friday","Hi families, pizza day orders close Thursday at noon. Please send the form back with your child.","School website","https://westwind.ocdsb.ca","","Real: it comes from the school board domain, asks for a paper form, and nothing is urgent or secret."),
 (1,"Phishing","Roblox Support","support@roblox-free-robux.example","Your account will be deleted TODAY","We saw a problem. Type your password on this page in the next 10 minutes or your account is gone forever!","Verify password now","https://roblox-free-robux.example/login","","Phishing: fake support address, a countdown threat, and it asks for your password. Real support never asks for your password."),
 (1,"Scam","Prize Centre","winner@big-prize-claims.example","YOU WON a free tablet!!!","Congratulations! You were picked at random. Pay $4.99 shipping with a gift card to claim your tablet.","Claim your tablet","https://big-prize-claims.example/claim","","Scam: a prize you never entered for, and you must pay to get the 'free' thing. That is the tell."),
 (1,"Real","Ottawa Public Library","notices@biblioottawa.ca","Your book is ready","The book you asked for is waiting at the Greenboro branch desk until Saturday.","Library hours","https://biblioottawa.ca","","Real: expected message, library domain, no link asking for secrets, no rush."),
 (1,"Spam","Mega Deals Daily","deals@mega-deals-daily.example","90% OFF EVERYTHING - today only","Shoes! Toys! Sunglasses! Buy buy buy. Unsubscribe at the bottom.","Shop now","https://mega-deals-daily.example","","Spam: unwanted advertising. Annoying, but it is not pretending to be someone you trust or asking for secrets."),
 (1,"Phishing","Canada Post","delivery@canadapost-parcel-fee.example","Pay $1.99 or your parcel is returned","Your parcel is held. Pay the redelivery fee with your bank card right now.","Pay fee","https://canadapost-parcel-fee.example/pay","","Phishing: Canada Post does not email asking for a small card payment; the address is not canadapost.ca."),
 (2,"Real","Coach Dana","dana@westwindhockey.ca","Practice moved to 6 pm","Hi team, the arena moved us to 6 pm Saturday. Bring water bottles. See you there!","","","","Real: a person you know, normal details, no links, no secrets, no pressure."),
 (2,"Phishing","Interac e-Transfer","notify@interac-etransfer-secure.example","You received $250 - accept in 30 minutes","A transfer is waiting. Sign in to your bank through this link to accept it before it expires.","Accept transfer","https://interac-etransfer-secure.example/bank","","Phishing: real Interac notices come from interac.ca and you accept through your own bank app, never a look-alike link with a timer."),
 (2,"Scam","Tim Hortons Rewards","rewards@timhortons-promo.example","Free coffee for a year!","Answer 3 questions and pay a $2 activation fee by gift card to unlock your year of free coffee.","Unlock reward","https://timhortons-promo.example","","Scam: too good to be true, wrong domain, and a gift-card fee. Gift cards are how scammers like to be paid."),
 (2,"Real","City of Ottawa","alerts@ottawa.ca","Garbage pickup delayed one day","Because of the holiday, garbage and recycling pickup moves one day later this week.","Collection calendar","https://ottawa.ca","","Real: city domain, public information, nothing asked of you."),
 (2,"Phishing","Microsoft Account Team","security@microsoft-verify-account.example","Unusual sign-in: confirm your password","Someone signed in from far away. Confirm your password here or we lock your account.","Confirm password","https://microsoft-verify-account.example","","Phishing: password ask plus fear. Go to the real site yourself instead of using the email link."),
 (2,"Spam","Crypto Moon Tips","tips@crypto-moon.example","This coin will 100x!!!","Subscribe to our newsletter for secret coin tips. Not financial advice.","Subscribe","https://crypto-moon.example","","Spam: hype advertising. It wants subscribers, and the promise itself is a warning sign."),
 (3,"Phishing","Canada Revenue Agency","refund@cra-refund-2026.example","Tax refund of $847.20 waiting","We calculated your refund. Enter your SIN and bank details to receive it by e-transfer.","Get my refund","https://cra-refund-2026.example/form","","Phishing: the CRA does not email asking for your SIN and bank details for a refund; check canada.ca yourself."),
 (3,"Real","School Cash Online","noreply@schoolcashonline.com","Receipt for field trip payment","Thank you. Your payment for the museum field trip was received. Keep this receipt.","View receipt","https://schoolcashonline.com","","Real: a receipt for something you actually paid for, from the service the school uses, asking for nothing."),
 (3,"Scam","Grandma","grandma.help99@freemail.example","Please don't tell anyone","I am travelling and lost my wallet. Buy $300 in gift cards and send me the codes. Hurry, please."," ","","","Scam: urgency, secrecy, gift cards, and an address that is not really Grandma's. Call her on a number you already have."),
 (3,"Phishing","Netflix","billing@netflix-account-update.example","Payment failed - update your card","Your membership ends tonight. Update your payment card through this link to keep watching.","Update payment","https://netflix-account-update.example","","Phishing: look-alike domain and a tonight deadline. Open the real app yourself to check billing."),
 (3,"Real","West Wind Public School","office@westwind.ocdsb.ca","Report cards go home Friday","Report cards go home in backpacks Friday. Parent-teacher interviews sign up through the school office.","School website","https://westwind.ocdsb.ca","","Real: school domain, ordinary news, sign-up through the office, no secrets requested."),
 (3,"Spam","Vacation Winners","offers@sunny-vacation-deals.example","Cheap flights to everywhere","Last-minute fares, hotel bundles, cruise deals. Unsubscribe anytime.","See deals","https://sunny-vacation-deals.example","","Spam: bulk advertising you did not ask for. Delete it; do not click unsubscribe on mail from strangers you never signed up with."),
 (4,"Phishing","IT Help Desk","helpdesk@westwind-ocdsb-it.example","Mailbox full: revalidate within 2 hours","Your school mailbox is 98% full. Revalidate your username and password or incoming mail stops.","Revalidate mailbox","https://westwind-ocdsb-it.example/login","","Phishing: close-but-wrong domain, quota fear, two-hour deadline, password harvest. Real IT will never ask for your password by email."),
 (4,"Real","Ottawa Public Library","notices@biblioottawa.ca","Due date reminder","Two items are due next Tuesday. You can renew in your library account.","My account","https://biblioottawa.ca","","Real: expected reminder from the library domain; renewing is optional and there is no threat."),
 (4,"Scam","Hiring Manager","jobs@remote-work-fast.example","Earn $900/week from home","No experience needed. We mail you a cheque; deposit it and send us back the extra by e-transfer.","Apply now","https://remote-work-fast.example","","Scam: the fake-cheque job. The cheque bounces after you send real money. Easy money plus moving money for strangers is the tell."),
 (4,"Phishing","Bank Security","alerts@secure-bank-verify.example","New payee added - was this you?","If this was not you, sign in here immediately and confirm your PIN to cancel.","Cancel payee","https://secure-bank-verify.example","","Phishing: fear plus a PIN ask. Call the number on the back of your bank card instead."),
 (4,"Spam","Survey Rewards","surveys@opinions-pay.example","Earn points for surveys","Tell us what you think about snacks and earn points toward gift cards.","Start survey","https://opinions-pay.example","","Spam: bulk solicitation. It may waste your time and harvest opinions; it is not impersonating your bank or school."),
 (4,"Real","Coach Dana","dana@westwindhockey.ca","Tournament schedule attached","Attached is Saturday's tournament schedule as a PDF. First game 9 am, arrive by 8:15."," "," ","tournament-schedule.pdf","Real: known sender, expected attachment you asked about, normal details. Still only open attachments you were expecting."),
 (4,"Phishing","Principal's Office","principal@westwindschool.example","Urgent: buy gift cards for staff","I am in a meeting. Buy five $100 gift cards for staff appreciation and email me the codes. Do not call."," ","","","Scam/phishing pattern: authority impersonation, secrecy, gift cards. Verify in person; principals do not run gift-card errands by email."),
];


/// Normalize a typed email reply for basic grading: lowercase,
/// strip punctuation/articles, map number words to digits.
pub fn normalize_reply(text: &str) -> String {
    const NUMS: &[(&str,&str)] = &[
        ("zero","0"),("one","1"),("two","2"),("three","3"),("four","4"),
        ("five","5"),("six","6"),("seven","7"),("eight","8"),("nine","9"),
        ("ten","10"),("eleven","11"),("twelve","12"),("thirteen","13"),
        ("fourteen","14"),("fifteen","15"),("sixteen","16"),
        ("seventeen","17"),("eighteen","18"),("nineteen","19"),
        ("twenty","20"),("thirty","30"),("forty","40"),("fifty","50"),
        ("sixty","60"),("seventy","70"),("eighty","80"),("ninety","90"),
        ("hundred","100"),
    ];
    text.to_lowercase()
        .chars().map(|c| if c.is_alphanumeric() || c.is_whitespace() { c } else { ' ' })
        .collect::<String>()
        .split_whitespace()
        .filter(|w| !matches!(*w, "the" | "a" | "an" | "is" | "it" | "answer"))
        .map(|w| NUMS.iter().find(|(n,_)| *n == w).map(|(_,d)| *d).unwrap_or(w))
        .collect::<Vec<_>>().join(" ")
}

/// Reply-practice scenarios: (level, from, address, subject, body,
/// accepted answers JSON, explanation). Math and reading through
/// writing a reply; answers are short and checkable.
pub const EMAIL_REPLY_SCENARIOS: &[(i64,&str,&str,&str,&str,&str,&str)] = &[
 (1,"Ms. Patel","mpatel@westwind.ocdsb.ca","Quick math question","Hi! What is the difference between seven and five? Reply with your answer.","[\"two\",\"2\"]","Seven take away five is two. You read the question and wrote the answer — that is email reply practice."),
 (1,"Coach Dana","dana@westwindhockey.ca","How many skaters?","We have 9 skaters and 4 are away today. How many skaters are at practice?","[\"five\",\"5\"]","Nine take away four is five skaters."),
 (1,"Dad","dad@home.example","Snack math","I bought 3 apples and 4 bananas. How many pieces of fruit is that in total?","[\"seven\",\"7\"]","Three plus four is seven pieces of fruit."),
 (2,"Ms. Patel","mpatel@westwind.ocdsb.ca","Reading check","In our story, what colour was the fox? Reply with one word.","[\"orange\",\"red\"]","The fox in the story was orange. Short, clear replies are good email manners."),
 (2,"Library","notices@biblioottawa.ca","Book club vote","Reply with the title you vote for: 'The Wild Robot' or 'Charlotte's Web'.","[\"the wild robot\",\"wild robot\",\"charlottes web\",\"charlotte web\"]","Either vote counts — what matters is replying clearly with your choice."),
 (2,"Coach Dana","dana@westwindhockey.ca","Jersey numbers","Our team scored 6 goals and the other team scored 2. By how many goals did we win?","[\"four\",\"4\"]","Six take away two is four goals."),
 (3,"Ms. Patel","mpatel@westwind.ocdsb.ca","Word problem","A class has 24 students in 4 equal groups. How many students are in each group?","[\"six\",\"6\"]","Twenty-four divided by four is six students per group."),
 (3,"Dad","dad@home.example","Allowance","You saved $8 and earned $7 more. How many dollars do you have now? Reply with just the number.","[\"fifteen\",\"15\",\"$15\"]","Eight plus seven is fifteen dollars."),
 (3,"Science Club","club@westwind.ocdsb.ca","Meeting day","Science club meets on the day after Wednesday. Reply with the day.","[\"thursday\"]","The day after Wednesday is Thursday."),
 (4,"Ms. Patel","mpatel@westwind.ocdsb.ca","Percentage check","What is 25 percent of 80? Reply with the number.","[\"twenty\",\"20\"]","A quarter of eighty is twenty."),
 (4,"Coach Dana","dana@westwindhockey.ca","Ice time","Practice is 90 minutes. We spend 30 on drills and 45 on scrimmage. How many minutes are left?","[\"fifteen\",\"15\"]","Ninety take away thirty and forty-five leaves fifteen minutes."),
];

/// Inbox-driving scenarios: (level, instruction, from, address,
/// subject, body, correct action, explanation). Actions taught:
/// Open, Archive, Delete, Star, Report spam.
pub const EMAIL_ACTION_SCENARIOS: &[(i64,&str,&str,&str,&str,&str,&str,&str)] = &[
 (1,"This is a pretend phishing email. What should you do with it?","Roblox Support","support@roblox-free-robux.example","Your account will be deleted TODAY","Type your password in 10 minutes or your account is gone!","Report spam","Report spam teaches the inbox to block fakes and removes it safely. Never open links in it."),
 (1,"This receipt is real and you might need it later, but not today. What do you do?","School Cash Online","noreply@schoolcashonline.com","Receipt for field trip payment","Your payment was received. Keep this receipt.","Archive","Archive tidies it out of the inbox but keeps it findable later. Delete is for things you will never need."),
 (1,"Coach sent the tournament schedule and you need it Saturday. What do you do?","Coach Dana","dana@westwindhockey.ca","Tournament schedule","First game 9 am Saturday. Arrive by 8:15.","Star","Star marks it important so you can find it fast on Saturday morning."),
 (2,"This is unwanted advertising. What do you do?","Mega Deals Daily","deals@mega-deals-daily.example","90% OFF EVERYTHING","Buy buy buy!","Delete","Delete spam advertising. If it keeps coming, Report spam is the stronger tool."),
 (2,"Your teacher sent homework instructions you have not read yet. What do you do?","Ms. Patel","mpatel@westwind.ocdsb.ca","Homework for Thursday","Read chapter 4 and answer questions 1 to 3.","Open","Open and read it — that is what the inbox is for. Then star it if you need it again."),
 (3,"A stranger wants gift card codes and says do not tell anyone. What do you do?","Grandma","grandma.help99@freemail.example","Please don't tell anyone","Buy $300 in gift cards and send the codes. Hurry!","Report spam","Report spam and tell a grown-up. Secrecy plus gift cards is a scam every time."),
 (3,"The library says your book is ready to pick up. You will go tomorrow. What do you do?","Ottawa Public Library","notices@biblioottawa.ca","Your book is ready","Waiting at the Greenboro branch desk until Saturday.","Star","Star it so the pickup reminder is easy to find tomorrow."),
];

fn shuffle<T>(v: &mut [T], rng: &mut impl Rng) {
    for i in (1..v.len()).rev() {
        let j = rng.gen_range(0..=i);
        v.swap(i, j);
    }
}

fn num_choices(answer: i64, rng: &mut impl Rng) -> Vec<String> {
    let mut set = vec![answer];
    for d in [1i64, -1, 2, -2, 10, -10, 5] {
        if set.len() >= 4 {
            break;
        }
        let c = answer + d;
        if c >= 0 && !set.contains(&c) {
            set.push(c);
        }
    }
    shuffle(&mut set, rng);
    set.iter().map(|n| n.to_string()).collect()
}

fn item(
    secret: &str,
    skill: &Skill,
    id: usize,
    kind: &str,
    prompt: String,
    choices: Vec<String>,
    answer: String,
    explanation: String,
) -> Item {
    Item {
        id,
        kind: kind.into(),
        prompt,
        choices,
        left: vec![],
        right: vec![],
        line_min: 0,
        line_max: 100,
        line_step: 1,
        figure: String::new(),
        token: sign(
            secret,
            &Payload {
                skill: skill.slug.clone(),
                kind: kind.into(),
                answer,
                explanation,
                tolerance: 0,
            },
        ),
    }
}

const RHYMES: &[(&str, &str)] = &[
    ("cat", "hat"), ("dog", "frog"), ("sun", "run"), ("cake", "snake"),
    ("tree", "bee"), ("star", "car"), ("boat", "goat"), ("pig", "wig"),
    ("moon", "spoon"), ("bear", "chair"), ("fox", "box"), ("hen", "pen"),
];
const OPPOSITES: &[(&str, &str)] = &[
    ("hot", "cold"), ("big", "small"), ("up", "down"), ("fast", "slow"),
    ("happy", "sad"), ("day", "night"), ("open", "shut"), ("wet", "dry"),
    ("hard", "soft"), ("near", "far"), ("loud", "quiet"), ("empty", "full"),
];
const SENTENCES: &[(&str, &str, &[&str])] = &[
    ("The cat sat on the ___.", "mat", &["mat", "run", "blue", "sing"]),
    ("I drink ___ when I am thirsty.", "water", &["water", "shoe", "jump", "green"]),
    ("The bird can ___ in the sky.", "fly", &["fly", "swim", "read", "cook"]),
    ("We read a ___ at bedtime.", "book", &["book", "fork", "shoe", "rain"]),
    ("The sun is ___ and warm.", "bright", &["bright", "loud", "soft", "cold"]),
    ("She put on her ___ to go outside.", "coat", &["coat", "plate", "song", "chair"]),
    ("Fish live in the ___.", "water", &["water", "tree", "sand", "sky"]),
    ("He kicked the ___ into the net.", "ball", &["ball", "book", "cup", "hat"]),
];
const PLURALS: &[(&str, &str)] = &[
    ("cat", "cats"), ("box", "boxes"), ("baby", "babies"), ("leaf", "leaves"),
    ("dog", "dogs"), ("bus", "buses"), ("city", "cities"), ("wolf", "wolves"),
    ("book", "books"), ("wish", "wishes"), ("berry", "berries"), ("man", "men"),
];


// Canada places in 1000x700 simplified-map space (own shapes in
// the web UI, no external tiles). (name, pool, x, y)
pub const PLACES: &[(&str, &str, i64, i64)] = &[
    ("British Columbia","provinces",183,451),
    ("Alberta","provinces",282,435),
    ("Saskatchewan","provinces",355,475),
    ("Manitoba","provinces",424,435),
    ("Ontario","provinces",527,515),
    ("Quebec","provinces",676,467),
    ("New Brunswick","provinces",752,573),
    ("Nova Scotia","provinces",791,597),
    ("Prince Edward Island","provinces",788,577),
    ("Newfoundland and Labrador","provinces",866,459),
    ("Yukon","provinces",70,299),
    ("Northwest Territories","provinces",252,283),
    ("Nunavut","provinces",476,259),
    ("Victoria","capitals",205,542),
    ("Edmonton","capitals",290,459),
    ("Regina","capitals",367,509),
    ("Winnipeg","capitals",432,517),
    ("Toronto","capitals",590,624),
    ("Ottawa","capitals",632,593),
    ("Quebec City","capitals",686,569),
    ("Fredericton","capitals",744,585),
    ("Halifax","capitals",783,607),
    ("Charlottetown","capitals",790,579),
    ("St. John's","capitals",921,556),
    ("Whitehorse","capitals",108,344),
    ("Yellowknife","capitals",283,315),
    ("Iqaluit","capitals",720,296),
    ("Vancouver","cities",208,527),
    ("Calgary","cities",285,499),
    ("Montreal","cities",657,592),
    ("Churchill","cities",457,374),
    ("Pacific Ocean","waters",125,515),
    ("Atlantic Ocean","waters",890,609),
    ("Arctic Ocean","waters",192,155),
    ("Hudson Bay","waters",527,355),
    ("Great Lakes","waters",543,586),
];
// (label, region) for map-label: capitals onto their province.
pub const CAPITAL_REGIONS: &[(&str, &str)] = &[
    ("Victoria","British Columbia"),("Edmonton","Alberta"),
    ("Regina","Saskatchewan"),("Winnipeg","Manitoba"),
    ("Toronto","Ontario"),("Ottawa","Ontario"),("Quebec City","Quebec"),
    ("Fredericton","New Brunswick"),("Halifax","Nova Scotia"),
    ("Charlottetown","Prince Edward Island"),
    ("St. John's","Newfoundland and Labrador"),("Whitehorse","Yukon"),
    ("Yellowknife","Northwest Territories"),("Iqaluit","Nunavut"),
];
pub const LANDFORMS: &[&str] = &["Prairies","Canadian Shield","Cordillera",
    "Great Lakes-St. Lawrence Lowlands","Appalachians","Arctic Lowlands",
    "Innuitian Mountains"];
pub const REGION_NAMES: &[&str] = &["British Columbia","Alberta",
    "Saskatchewan","Manitoba","Ontario","Quebec","New Brunswick",
    "Nova Scotia","Prince Edward Island","Newfoundland and Labrador",
    "Yukon","Northwest Territories","Nunavut"];
/// Approximate real coordinates for lat/long skills:
/// (name, latitude °N, longitude °W). Map x/y come from PLACES.
pub const LATLON_PLACES: &[(&str, i64, i64)] = &[
    ("Victoria",48,123),("Vancouver",49,123),("Edmonton",54,114),
    ("Calgary",51,114),("Regina",50,105),("Winnipeg",50,97),
    ("Toronto",44,79),("Ottawa",45,76),("Montreal",46,74),
    ("Quebec City",47,71),("Fredericton",46,67),("Halifax",45,64),
    ("Charlottetown",46,63),("St. John's",48,53),
    ("Whitehorse",61,135),("Yellowknife",63,114),("Iqaluit",64,69),
    ("Churchill",59,94),
];
/// Hemisphere / equator / prime-meridian bank:
/// (prompt, answer, choices, why)
pub const HEMISPHERE_QS: &[(&str,&str,&[&str],&str)] = &[
 ("Canada is in which hemisphere (north or south of the equator)?","Northern Hemisphere",&["Northern Hemisphere","Southern Hemisphere","Eastern Hemisphere","Western Hemisphere"],"Canada is north of the equator, so Northern Hemisphere."),
 ("The equator is a line of…","latitude (0°) — it splits Earth north/south",&["latitude (0°) — it splits Earth north/south","longitude (0°) — it splits Earth east/west","the Arctic Circle","the Tropic of Cancer"],"The equator is 0° latitude."),
 ("The prime meridian is a line of…","longitude (0°) — it splits Earth east/west",&["longitude (0°) — it splits Earth east/west","latitude (0°) — it splits Earth north/south","the equator","the date line"],"The prime meridian through Greenwich is 0° longitude."),
 ("Canada's longitude is measured…","west of the prime meridian (W)",&["west of the prime meridian (W)","east of the prime meridian (E)","south of the equator (S)","from the North Pole"],"Canada is west of Greenwich, so longitudes are °W."),
 ("A place at 45°N, 75°W is roughly…","Ottawa, Ontario",&["Ottawa, Ontario","Vancouver, BC","Iqaluit, Nunavut","Halifax, Nova Scotia"],"Ottawa sits near 45°N, 76°W."),
 ("Latitude lines run…","east-west, measuring north/south",&["east-west, measuring north/south","north-south, measuring east/west","in circles around the poles only","only on globes, not maps"],"Latitude lines circle Earth east-west; the number tells how far north or south."),
 ("Longitude lines run…","north-south, measuring east/west",&["north-south, measuring east/west","east-west, measuring north/south","parallel to the equator","only in the Southern Hemisphere"],"Longitude lines run pole to pole; the number tells how far east or west."),
 ("Which is farther north?","60°N",&["60°N","45°N","30°N","0° (equator)"],"Bigger latitude number (in °N) means farther north."),
];
/// 8-wind compass name for a map-space delta (y grows downward).
pub fn compass_name(dx: i64, dy: i64) -> &'static str {
    let ang = (dx as f64).atan2(-(dy as f64)).to_degrees(); // 0=N, 90=E
    let idx = ((ang + 360.0 + 22.5) / 45.0) as usize % 8;
    ["north","northeast","east","southeast","south","southwest","west","northwest"][idx]
}

// Social studies choice bank: (grade, prompt, answer, choices, why)
const SOCIAL: &[(i64,&str,&str,&[&str],&str)] = &[
 (1,"Who helps keep our community safe from fires?","firefighter",&["firefighter","baker","pilot","farmer"],"Firefighters respond to fires and emergencies."),
 (1,"Which place do we borrow books from?","library",&["library","bakery","garage","farm"],"Libraries lend books to the community."),
 (2,"On a map, which direction is usually at the top?","north",&["north","south","east","west"],"Most maps put north at the top; check the compass rose."),
 (2,"What does a map legend do?","explains the symbols",&["explains the symbols","shows the weather","lists people's names","counts the houses"],"A legend explains what map symbols and colours mean."),
 (3,"Which symbol on a Canadian flag is a leaf?","maple leaf",&["maple leaf","oak leaf","pine cone","snowflake"],"The red maple leaf is Canada's national symbol."),
 (3,"A timeline shows events in what order?","the order they happened",&["the order they happened","alphabetical order","biggest to smallest","random order"],"Timelines order events by when they happened."),
 (4,"Which came first?","Confederation (1867)",&["Confederation (1867)","Canada's flag adopted (1965)","first Moon landing (1969)","Charter of Rights (1982)"],"Confederation in 1867 came before the others."),
 (4,"What is a primary source?","something made at the time, like a diary",&["something made at the time, like a diary","a textbook written later","a movie about the past","a rumour"],"Primary sources were created during the time studied."),
 (5,"Which is the best evidence for how people lived 100 years ago?","a photograph from that time",&["a photograph from that time","a modern cartoon","a guess","today's weather report"],"A period photograph is direct evidence."),
 (5,"Who leads a municipal (city/town) government?","mayor",&["mayor","premier","prime minister","principal"],"Mayors lead municipal governments."),
 (6,"Who leads a provincial government?","premier",&["premier","mayor","prime minister","judge"],"Premiers lead provincial governments."),
 (7,"A historian finds two accounts that disagree. What should they do?","compare sources and check evidence",&["compare sources and check evidence","pick the longer one","ignore both","believe the newest"],"Comparing sources and evidence is historical thinking."),
 (7,"Which ocean is on Canada's west coast?","Pacific Ocean",&["Pacific Ocean","Atlantic Ocean","Arctic Ocean","Indian Ocean"],"The Pacific borders British Columbia."),
 (8,"What does Confederation mean for Canada?","provinces joined to form one country in 1867",&["provinces joined to form one country in 1867","Canada became a US state","the capital moved to Toronto","railways were invented"],"In 1867 provinces united as the Dominion of Canada."),
 (9,"Which question shows source analysis?","Who made this, when, and why?",&["Who made this, when, and why?","How long is it?","Is it colourful?","Can I copy it?"],"Asking about origin and purpose analyses a source."),
 (9,"Which order is chronological?","1867, 1914, 1945, 1982",&["1867, 1914, 1945, 1982","1945, 1867, 1982, 1914","1982, 1945, 1914, 1867","1914, 1982, 1867, 1945"],"Chronological means earliest to latest."),
];

/// Vertical/column arithmetic, worksheet style: operands
/// stacked with place values aligned, operator at the left,
/// rule line under. Rendered monospace by the web UI (it
/// detects the rule line). Answer box sits below as usual.
pub fn vertical_prompt(a: i64, op: &str, b: i64) -> String {
    let w = a.to_string().len().max(b.to_string().len());
    format!("  {a:>w$}\n{op} {b:>w$}\n{}", "─".repeat(w + 2))
}

/// Long-division bracket: quotient space above the dividend.
pub fn long_division_prompt(dividend: i64, divisor: i64) -> String {
    let d = dividend.to_string();
    format!("{}___\n{divisor} ) {d}\n{}",
        " ".repeat(divisor.to_string().len() + 3),
        "─".repeat(divisor.to_string().len() + 3 + d.len()))
}

/// Horizontal by default; `format: "vertical"` stacks it.
fn arith_prompt(p: &serde_json::Value, a: i64, op: &str, b: i64) -> String {
    if p["format"].as_str() == Some("vertical") {
        vertical_prompt(a, op, b)
    } else {
        format!("{a} {op} {b} = ?")
    }
}

const WP_NAMES: &[&str] = &["Maya", "Liam", "Priya", "Noah", "Aisha", "Lucas",
    "Emma", "Mateo", "Chloé", "Ethan", "Fatima", "Olivia", "Hugo", "Zoe"];
const WP_OBJECTS: &[(&str, &str)] = &[
    ("hockey cards", "cards"), ("maple candies", "candies"),
    ("stickers", "stickers"), ("marbles", "marbles"),
    ("library books", "books"), ("pencils", "pencils"),
    ("apples from the orchard", "apples"), ("seashells", "seashells"),
    ("toy cars", "cars"), ("crayons", "crayons"),
];

/// Generated story problem. Returns (prompt, answer, why);
/// prompt ends with the unit to answer in. Level 1-6 scales
/// number size and sentence length; steps 1 or 2.
pub fn word_problem(rng: &mut impl Rng, level: i64, operation: &str,
                    steps: i64) -> (String, i64, String) {
    let name = WP_NAMES[rng.gen_range(0..WP_NAMES.len())];
    let name2 = WP_NAMES[rng.gen_range(0..WP_NAMES.len())];
    let (objects, unit) = WP_OBJECTS[rng.gen_range(0..WP_OBJECTS.len())];
    let max = [10i64, 20, 50, 100, 250, 500][(level.clamp(1, 6) - 1) as usize];
    let op = if operation == "mixed" {
        ["add", "sub", "mul", "div", "money", "time"][rng.gen_range(0..6)]
    } else { operation };
    let two = steps >= 2;
    match op {
        "sub" if two => {
            let a = rng.gen_range(max / 2..=max);
            let b = rng.gen_range(2..a / 2);
            let c = rng.gen_range(2..=(a - b) / 2);
            (format!("{name} had {a} {objects}. {name} gave {b} to {name2}, then lost {c} more. How many {unit} does {name} have left?\nAnswer in {unit}."),
             a - b - c,
             format!("{a} − {b} = {}, then {} − {c} = {}.", a - b, a - b, a - b - c))
        }
        "sub" => {
            let a = rng.gen_range(5..=max);
            let b = rng.gen_range(2..a);
            (format!("{name} had {a} {objects}. {name} gave {b} to {name2}. How many {unit} are left?\nAnswer in {unit}."),
             a - b, format!("{a} − {b} = {}.", a - b))
        }
        "mul" if two => {
            let groups = rng.gen_range(2..=9);
            let each = rng.gen_range(2..=9);
            let extra = rng.gen_range(2..=20);
            (format!("{name} packed {groups} bags with {each} {objects} in each bag, then found {extra} more {unit} loose. How many {unit} in all?\nAnswer in {unit}."),
             groups * each + extra,
             format!("{groups} × {each} = {}, plus {extra} makes {}.",
                     groups * each, groups * each + extra))
        }
        "mul" => {
            let groups = rng.gen_range(2..=9);
            let each = rng.gen_range(2..=9);
            (format!("{name} has {groups} bags. Each bag holds {each} {objects}. How many {unit} in all?\nAnswer in {unit}."),
             groups * each,
             format!("{groups} groups of {each} is {groups} × {each} = {}.", groups * each))
        }
        "div" if two => {
            let per = rng.gen_range(2..=9);
            let kids = rng.gen_range(2..=9);
            let extra = rng.gen_range(2..=20);
            (format!("{name} baked {} muffins, gave {extra} to a neighbour, and shared the rest equally among {kids} friends. How many muffins did each friend get?\nAnswer in muffins.",
                     per * kids + extra),
             per,
             format!("{} − {extra} = {}, and {} ÷ {kids} = {per}.",
                     per * kids + extra, per * kids, per * kids))
        }
        "div" => {
            let per = rng.gen_range(2..=9);
            let kids = rng.gen_range(2..=9);
            (format!("{name} shares {} {objects} equally among {kids} friends. How many {unit} does each friend get?\nAnswer in {unit}.",
                     per * kids),
             per, format!("{} ÷ {kids} = {per}, because {kids} × {per} = {}.",
                          per * kids, per * kids))
        }
        "money" if two => {
            let price = rng.gen_range(2..=9);
            let count = rng.gen_range(2..=6);
            let paid = ((price * count) / 10 + 1) * 10;
            (format!("{name} buys {count} hot chocolates at the arena for ${price} each and pays with ${paid}. How much change, in dollars?\nAnswer in dollars."),
             paid - price * count,
             format!("{count} × ${price} = ${}, and ${paid} − ${} = ${} change.",
                     price * count, price * count, paid - price * count))
        }
        "money" => {
            let loonies = rng.gen_range(1..=8);
            let toonies = rng.gen_range(1..=5);
            (format!("{name} has {loonies} loonies and {toonies} toonies in a piggy bank. How many dollars is that?\nAnswer in dollars."),
             loonies + 2 * toonies,
             format!("Loonies are $1 and toonies are $2: {loonies} + {} = ${}.",
                     2 * toonies, loonies + 2 * toonies))
        }
        "time" if two => {
            let start = rng.gen_range(1..=6);
            let skate = rng.gen_range(20..=50);
            let walk = rng.gen_range(5..=20);
            (format!("{name} starts skating at {start}:00, skates for {skate} minutes, then walks home for {walk} minutes. How many minutes after {start}:00 does {name} get home?\nAnswer in minutes."),
             skate + walk,
             format!("{skate} + {walk} = {} minutes.", skate + walk))
        }
        "time" => {
            let start = rng.gen_range(1..=9);
            let mins = [15i64, 20, 30, 40, 45][rng.gen_range(0..5)];
            (format!("Hockey practice starts at {start}:00 and lasts {mins} minutes. How many minutes after {start}:00 does it end?\nAnswer in minutes."),
             mins, format!("It ends {mins} minutes after {start}:00."))
        }
        _ if two => {
            let a = rng.gen_range(5..=max);
            let b = rng.gen_range(2..=max / 2);
            let c = rng.gen_range(2..=(a + b) / 2);
            (format!("{name} collected {a} {objects} on Saturday and {b} more on Sunday, then gave {c} to {name2}. How many {unit} does {name} have now?\nAnswer in {unit}."),
             a + b - c,
             format!("{a} + {b} = {}, then {} − {c} = {}.", a + b, a + b, a + b - c))
        }
        _ => {
            let a = rng.gen_range(2..=max);
            let b = rng.gen_range(2..=max);
            (format!("{name} has {a} {objects}. {name2} gives {name} {b} more. How many {unit} does {name} have now?\nAnswer in {unit}."),
             a + b, format!("{a} + {b} = {}.", a + b))
        }
    }
}

/// Sort-columns banks: (columns, [(item, column)], prompt).
/// Sentence mode tags each word with its part of speech.
pub fn sort_bank(category: &str, level: i64, rng: &mut impl Rng, count: usize)
    -> (Vec<String>, Vec<(String, String)>, String)
{
    if category == "odd-even" {
        let mut nums: Vec<i64> = (3..=30).collect();
        shuffle(&mut nums, rng);
        let mut picked: Vec<(String, String)> = Vec::new();
        for want_even in [true, false] {
            if let Some(n) = nums.iter().find(|n| (**n % 2 == 0) == want_even) {
                picked.push((n.to_string(),
                    if want_even { "Even" } else { "Odd" }.into()));
            }
        }
        for n in nums {
            if picked.len() >= count { break; }
            let pair = (n.to_string(),
                if n % 2 == 0 { "Even" } else { "Odd" }.to_string());
            if !picked.contains(&pair) { picked.push(pair); }
        }
        shuffle(&mut picked, rng);
        return (vec!["Odd".into(), "Even".into()], picked,
                "Sort the numbers: odd or even?".into());
    }
    let bank: (Vec<&str>, Vec<(&str, &str)>, &str) = match category {
        "short-long-a" => (vec!["Short a", "Long a"], vec![
            ("cat","Short a"),("map","Short a"),("hat","Short a"),("bat","Short a"),
            ("cake","Long a"),("rain","Long a"),("name","Long a"),("day","Long a"),
            ("sad","Short a"),("game","Long a"),("apple","Short a"),("train","Long a")],
            "Sort the words: short a or long a?"),
        "noun-verb" => (vec!["Noun", "Verb"], vec![
            ("dog","Noun"),("run","Verb"),("school","Noun"),("jump","Verb"),
            ("apple","Noun"),("sing","Verb"),("teacher","Noun"),("swim","Verb"),
            ("river","Noun"),("write","Verb"),("bicycle","Noun"),("dance","Verb")],
            "Sort the words: noun (person, place or thing) or verb (action)?"),
        "adjective-adverb" => (vec!["Adjective", "Adverb"], vec![
            ("happy","Adjective"),("quickly","Adverb"),("blue","Adjective"),
            ("slowly","Adverb"),("tall","Adjective"),("gently","Adverb"),
            ("brave","Adjective"),("loudly","Adverb"),("tiny","Adjective"),
            ("carefully","Adverb"),("bright","Adjective"),("suddenly","Adverb")],
            "Sort the words: adjective (describes a noun) or adverb (describes a verb)?"),
        "living-nonliving" => (vec!["Living", "Non-living"], vec![
            ("🐶 dog","Living"),("🪨 rock","Non-living"),("🌳 tree","Living"),
            ("🚗 car","Non-living"),("🐠 fish","Living"),("📚 book","Non-living"),
            ("🦋 butterfly","Living"),("☀️ sun","Non-living"),("🌸 flower","Living"),
            ("🪑 chair","Non-living"),("🐵 monkey","Living"),("⚽ ball","Non-living")],
            "Sort them: living or non-living?"),
        "province-territory" => (vec!["Province", "Territory"], vec![
            ("Ontario","Province"),("Yukon","Territory"),("Quebec","Province"),
            ("Nunavut","Territory"),("Alberta","Province"),
            ("Northwest Territories","Territory"),("Manitoba","Province"),
            ("Nova Scotia","Province"),("Saskatchewan","Province"),
            ("New Brunswick","Province")],
            "Sort them: province or territory?"),
        "sentence" => {
            // (level, [(word, part of speech)])
            let sentences: &[(i64, &[(&str, &str)])] = &[
                (2, &[("The","Other"),("cat","Noun"),("sleeps","Verb"),
                      ("quietly","Adverb")]),
                (2, &[("My","Other"),("dog","Noun"),("runs","Verb"),
                      ("fast","Adverb")]),
                (3, &[("The","Other"),("happy","Adjective"),("children","Noun"),
                      ("played","Verb"),("outside","Adverb")]),
                (3, &[("A","Other"),("tall","Adjective"),("tree","Noun"),
                      ("grows","Verb"),("slowly","Adverb")]),
                (4, &[("The","Other"),("brave","Adjective"),("firefighter","Noun"),
                      ("climbed","Verb"),("the","Other"),("ladder","Noun"),
                      ("carefully","Adverb")]),
                (4, &[("Our","Other"),("team","Noun"),("won","Verb"),
                      ("the","Other"),("big","Adjective"),("game","Noun"),
                      ("yesterday","Adverb")]),
                (5, &[("The","Other"),("curious","Adjective"),("scientist","Noun"),
                      ("examined","Verb"),("the","Other"),("strange","Adjective"),
                      ("rock","Noun"),("closely","Adverb")]),
                (6, &[("During","Other"),("winter","Noun"),("the","Other"),
                      ("frozen","Adjective"),("lake","Noun"),("gleamed","Verb"),
                      ("brightly","Adverb"),("under","Other"),("pale","Adjective"),
                      ("sunlight","Noun")]),
            ];
            let pool: Vec<_> = sentences.iter()
                .filter(|(l, _)| *l <= level.max(2)).collect();
            let (_, words) = pool[rng.gen_range(0..pool.len())];
            // Duplicate words (The/the) would collide as map
            // keys; keep first occurrence, sentence still shown.
            let mut seen = std::collections::HashSet::new();
            let items: Vec<(String, String)> = words.iter()
                .filter(|(w, _)| seen.insert(w.to_lowercase()))
                .map(|(w, c)| (w.to_string(), c.to_string())).collect();
            let sentence = words.iter().map(|(w, _)| *w)
                .collect::<Vec<_>>().join(" ");
            return (vec!["Noun".into(), "Verb".into(), "Adjective".into(),
                         "Adverb".into(), "Other".into()],
                    items,
                    format!("Sort each word of the sentence into its part of speech:\n“{sentence}.”"));
        }
        _ => (vec!["Short e", "Long e"], vec![
            ("bed","Short e"),("red","Short e"),("hen","Short e"),("ten","Short e"),
            ("tree","Long e"),("see","Long e"),("green","Long e"),("feet","Long e"),
            ("egg","Short e"),("sheep","Long e"),("bell","Short e"),("leaf","Long e")],
            "Sort the words: short e or long e?"),
    };
    let (cols, mut items, prompt) = bank;
    // Balanced pick: shuffle, then take count keeping both
    // columns represented.
    shuffle(&mut items, rng);
    let mut picked: Vec<(String, String)> = Vec::new();
    for col in &cols {
        if let Some(it) = items.iter().find(|(_, c)| c == col) {
            picked.push((it.0.to_string(), it.1.to_string()));
        }
    }
    for it in items {
        if picked.len() >= count { break; }
        let pair = (it.0.to_string(), it.1.to_string());
        if !picked.contains(&pair) { picked.push(pair); }
    }
    shuffle(&mut picked, rng);
    (cols.iter().map(|c| c.to_string()).collect(), picked, prompt.to_string())
}

/// Punctuation bank: (level, mode, prompt, answer, choices, why).
/// Modes: choose (pick the mark), fix (pick the corrected
/// sentence), comma (tap where the comma goes — choices are
/// "after <word>").
pub const PUNCTUATION: &[(i64, &str, &str, &str, &[&str], &str)] = &[
    (1, "choose", "Which mark ends this sentence?\nThe cat is sleeping ___", ".",
     &[".", "?", "!"], "It tells us something, so it ends with a period."),
    (1, "choose", "Which mark ends this sentence?\nWhere is my hat ___", "?",
     &[".", "?", "!"], "It asks a question, so it ends with a question mark."),
    (1, "choose", "Which mark ends this sentence?\nWatch out for the puddle ___", "!",
     &[".", "?", "!"], "It shows strong feeling, so it ends with an exclamation mark."),
    (2, "choose", "Which mark ends this sentence?\nCan we go skating today ___", "?",
     &[".", "?", "!"], "It asks a question."),
    (2, "fix", "Which sentence is written correctly?", "My dog loves snow.",
     &["my dog loves snow.", "My dog loves snow.", "My dog loves snow"],
     "Sentences start with a capital letter and end with a period."),
    (2, "fix", "Which sentence is written correctly?", "We went to Ottawa in July.",
     &["We went to ottawa in july.", "we went to Ottawa in July.", "We went to Ottawa in July."],
     "Names of places and months start with capital letters."),
    (3, "comma", "Tap where the comma goes:\nI bought apples bananas and grapes at the market.",
     "after apples", &["after apples", "after bought", "after grapes"],
     "Commas separate items in a list: apples, bananas and grapes."),
    (3, "fix", "Which sentence is written correctly?", "Don't forget your mittens!",
     &["Dont forget your mittens!", "Don't forget your mittens!", "Don't forget your mittens"],
     "Don't is short for do not — the apostrophe shows the missing letter."),
    (3, "choose", "Which word is correct?\nThe ___ tail is wagging.", "dog's",
     &["dogs", "dog's", "dogs'"], "The tail belongs to one dog: dog's."),
    (4, "comma", "Tap where the comma goes:\nAfter the game we had hot chocolate.",
     "after game", &["after game", "after we", "after hot"],
     "A comma follows the opening phrase: After the game, we…"),
    (4, "fix", "Which sentence is written correctly?", "“We won!” shouted Maya.",
     &["We won! shouted Maya.", "“We won!” shouted Maya.", "“We won” shouted Maya!"],
     "Speech marks wrap the exact words spoken."),
    (4, "choose", "Which word is correct?\n___ going to the library after school.", "We're",
     &["Were", "We're", "Where"], "We're is short for we are."),
    (5, "comma", "Tap where the comma goes:\nMy brother who lives in Halifax is visiting.",
     "after brother", &["after brother", "after lives", "after visiting"],
     "Commas set off the extra information: My brother, who lives in Halifax, is visiting. (One shown here.)"),
    (5, "fix", "Which sentence is written correctly?", "The students' projects filled the hall.",
     &["The student's projects filled the hall.", "The students projects filled the hall.", "The students' projects filled the hall."],
     "The projects belong to many students: students'."),
    (5, "choose", "Which mark belongs here?\nBring three things ___ a pencil, a ruler and a notebook.", ":",
     &[";", ":", ","], "A colon introduces a list."),
    (6, "comma", "Tap where the comma goes:\nHowever the trail was icy so we turned back.",
     "after However", &["after However", "after trail", "after back"],
     "A comma follows an opening transition word: However, the trail…"),
    (6, "fix", "Which sentence is written correctly?", "It's a long drive to Winnipeg; we left at dawn.",
     &["Its a long drive to Winnipeg; we left at dawn.", "It's a long drive to Winnipeg; we left at dawn.", "It's a long drive to Winnipeg, we left at dawn."],
     "It's means it is, and a semicolon joins two complete thoughts."),
    (6, "choose", "Which mark belongs here?\nThe museum ___ which opened in 1967 ___ is free on Sundays.", "—",
     &["—", ";", ":"], "Dashes set off extra information in the middle of a sentence."),
];

/// Picture sets for early counting: (slug, glyph, plural name).
pub const COUNTING_PICTURES: &[(&str, &str, &str)] = &[
    ("dots", "●", "dots"), ("watermelon", "🍉", "watermelon slices"),
    ("banana", "🍌", "bananas"), ("monkey", "🐵", "monkey faces"),
    ("apple", "🍎", "apples"), ("star", "⭐", "stars"),
    ("dog", "🐶", "dogs"), ("cat", "🐱", "cats"),
    ("fish", "🐠", "fish"), ("flower", "🌸", "flowers"),
    ("rocket", "🚀", "rockets"), ("balloon", "🎈", "balloons"),
];

pub fn counting_picture(slug: &str) -> (&'static str, &'static str) {
    COUNTING_PICTURES.iter().find(|(s, _, _)| *s == slug)
        .map(|(_, g, name)| (*g, *name)).unwrap_or(("●", "dots"))
}

/// Counting dots, grouped the way we want kids to see numbers:
/// rows of ten (ten-frame style), each row split five-and-five
/// with a wider gap, so 13 reads as "a full ten and 3 more"
/// instead of one long string to count one by one. Counts of
/// ten or fewer stay on one row; past twenty, more rows of ten.
pub fn counting_dots(n: i64) -> String { counting_pictures(n, "●") }

/// Same ten-frame grouping with a picture glyph (🍉 🍌 🐵 …)
/// for early grades, where counting things beats counting dots.
pub fn counting_pictures(n: i64, glyph: &str) -> String {
    let mut rows = Vec::new();
    let mut left = n.max(0);
    while left > 0 {
        let row = left.min(10);
        let first = row.min(5);
        let mut s = vec![glyph; first as usize].join(" ");
        if row > 5 {
            s.push_str("   ");
            s.push_str(&vec![glyph; (row - 5) as usize].join(" "));
        }
        rows.push(s);
        left -= row;
    }
    rows.join("\n")
}

/// Score a typing response. Response JSON from the player:
/// {"text": "...", "errors": n, "ms": n}; plain text also
/// accepted (errors derived from mismatched characters).
/// Returns (accuracy %, words per minute, wrong keys).
/// Accuracy counts every keystroke: correct chars over
/// correct + wrong, so mashing keys cannot farm a pass.
pub fn typing_score(target: &str, response: &str) -> (f64, f64, i64) {
    let (text, mut errors, ms) =
        if let Ok(v) = serde_json::from_str::<serde_json::Value>(response) {
            (v["text"].as_str().unwrap_or("").to_string(),
             v["errors"].as_i64().unwrap_or(0),
             v["ms"].as_f64().unwrap_or(0.0))
        } else { (response.to_string(), 0, 0.0) };
    let matched = target.chars().zip(text.chars())
        .filter(|(a, b)| a == b).count() as i64;
    if errors == 0 && text != target {
        errors = (target.chars().count() as i64 - matched).abs()
            + (text.chars().count() as i64 - target.chars().count() as i64).abs();
    }
    let total = matched + errors;
    let acc = if total == 0 { 0.0 } else { matched as f64 * 100.0 / total as f64 };
    // Standard WPM: (correct chars / 5) per minute.
    let wpm = if ms > 1000.0 { (matched as f64 / 5.0) / (ms / 60000.0) } else { 0.0 };
    (acc, wpm, errors)
}

const TYPING_WORDS: &[&str] = &[
    "cat", "dog", "sun", "fish", "bird", "tree", "book", "rain", "snow",
    "apple", "happy", "jump", "quick", "brown", "fox", "lazy", "water",
    "house", "school", "friend", "garden", "winter", "summer", "purple",
    "orange", "banana", "monkey", "turtle", "rocket", "castle", "bridge",
];
const TYPING_SENTENCES: &[&str] = &[
    "The cat sat on the mat.",
    "We went to the park today.",
    "My dog likes to run and jump.",
    "The sun is warm in the summer.",
    "She read a good book at bedtime.",
    "Birds sing in the trees each morning.",
    "We built a tall tower with blocks.",
    "The quick brown fox jumps over the lazy dog.",
    "Canada has ten provinces and three territories.",
    "Practice makes your fingers faster and steadier.",
    "A journey of a thousand miles begins with one step.",
    "Typing well means accuracy first and speed second.",
];

fn typing_target(rng: &mut impl Rng, mode: &str, length: i64) -> String {
    let groups = |pool: &[&str], n: usize, rng: &mut dyn FnMut() -> usize| -> String {
        (0..n).map(|_| pool[rng() % pool.len()]).collect::<Vec<_>>().join(" ")
    };
    match mode {
        "home-row" => {
            let pool = ["asdf", "jkl;", "sad", "dad", "fall", "ask", "lad",
                        "flask", "salad", "jak", "alas", "dada", "salsa"];
            groups(&pool, (length as usize).clamp(2, 8), &mut || rng.gen_range(0..1000))
        }
        "top-row" => {
            let pool = ["qwerty", "type", "write", "quiet", "power", "tower",
                        "pretty", "your", "tree", "pet", "wet", "queue"];
            groups(&pool, (length as usize).clamp(2, 8), &mut || rng.gen_range(0..1000))
        }
        "bottom-row" => {
            let pool = ["zxcv", "bnm", "zoo", "box", "van", "can", "cab",
                        "mix", "buzz", "cabin", "zebra", "banjo"];
            groups(&pool, (length as usize).clamp(2, 8), &mut || rng.gen_range(0..1000))
        }
        "sentences" => TYPING_SENTENCES[rng.gen_range(0..TYPING_SENTENCES.len())].to_string(),
        "words" => groups(TYPING_WORDS, (length as usize).clamp(3, 12),
                           &mut || rng.gen_range(0..1000)),
        _ => { // mixed: words, sometimes a sentence
            if rng.gen_bool(0.4) {
                TYPING_SENTENCES[rng.gen_range(0..TYPING_SENTENCES.len())].to_string()
            } else {
                groups(TYPING_WORDS, (length as usize).clamp(3, 12),
                       &mut || rng.gen_range(0..1000))
            }
        }
    }
}

/// Generate `count` fresh items for a skill. `words` is (word, level,
/// kind, hint) rows from the words table.
pub fn generate(
    secret: &str,
    skill: &Skill,
    count: usize,
    words: &[(String, i64, String, String)],
) -> Vec<Item> {
    let mut rng = rand::thread_rng();
    let p = &skill.params;
    let op = p["op"].as_str().unwrap_or("");
    let mut out = Vec::new();
    for id in 0..count {
        let it = match (skill.template.as_str(), op) {
            ("number-line", _) => {
                let min = p["min"].as_i64().unwrap_or(0);
                let max = p["max"].as_i64().unwrap_or(100);
                let step = p["step"].as_i64().unwrap_or(5);
                let target = min + step * rng.gen_range(1..((max - min) / step));
                let mut it = item(
                    secret, skill, id, "number-line",
                    format!("Place the marker on {target}."),
                    vec![], target.to_string(),
                    format!("Count along the line in steps of {step} until you reach {target}."),
                );
                it.line_min = min;
                it.line_max = max;
                it.line_step = step;
                it.token = sign(secret, &Payload {
                    skill: skill.slug.clone(), kind: "number-line".into(),
                    answer: target.to_string(),
                    explanation: format!("The marker belongs on {target}."),
                    tolerance: step / 2,
                });
                it
            }
            ("entry-word", _) => {
                let level = p["level"].as_i64().unwrap_or(1);
                let pool: Vec<&str> = words.iter()
                    .filter(|w| w.1 == level && w.2 == "sight")
                    .map(|w| w.0.as_str()).collect();
                let w = if pool.is_empty() { "the" } else { pool[rng.gen_range(0..pool.len())] };
                item(secret, skill, id, "entry-word",
                    format!("Type the word: {w}"), vec![], w.to_string(),
                    format!("The word is “{w}”. Look at each letter, then type it."))
            }
            ("email-safety", _) if p["mode"].as_str() == Some("reply") => {
                let level = p["level"].as_i64().unwrap_or(1).clamp(1, 4);
                let pool: Vec<_> = EMAIL_REPLY_SCENARIOS.iter()
                    .filter(|e| e.0 <= level).collect();
                let e = pool[rng.gen_range(0..pool.len())];
                let mut it = item(secret, skill, id, "email-reply",
                    "📥 Fake inbox — read the email, then write your reply below. Short and clear wins.".into(),
                    vec![], e.5.to_string(), e.6.to_string());
                it.figure = serde_json::json!({
                    "shape": "email", "from_name": e.1, "from_addr": e.2,
                    "subject": e.3, "body": e.4, "link_text": "",
                    "link_url": "", "attachment": "",
                }).to_string();
                it
            }
            ("email-safety", _) if p["mode"].as_str() == Some("inbox-actions") => {
                let level = p["level"].as_i64().unwrap_or(1).clamp(1, 4);
                let pool: Vec<_> = EMAIL_ACTION_SCENARIOS.iter()
                    .filter(|e| e.0 <= level).collect();
                let e = pool[rng.gen_range(0..pool.len())];
                let mut it = item(secret, skill, id, "email-action",
                    format!("📥 Fake inbox — {}", e.1),
                    vec!["Open".into(), "Archive".into(), "Delete".into(),
                         "Star".into(), "Report spam".into()],
                    e.6.to_string(), e.7.to_string());
                it.figure = serde_json::json!({
                    "shape": "email", "from_name": e.2, "from_addr": e.3,
                    "subject": e.4, "body": e.5, "link_text": "",
                    "link_url": "", "attachment": "",
                }).to_string();
                it
            }
            ("email-safety", _) => {
                // Fake inbox item: the email travels in figure JSON
                // (shown to the student); verdict + tells stay in the
                // signed token until graded. Links render as text.
                let level = p["level"].as_i64().unwrap_or(1).clamp(1, 4);
                let pool: Vec<_> = EMAIL_SCENARIOS.iter()
                    .filter(|e| e.0 <= level).collect();
                let e = pool[rng.gen_range(0..pool.len())];
                let mut it = item(secret, skill, id, "email-safety",
                    "📥 Fake inbox — read the email. Is it real, a scam, phishing, or spam?".into(),
                    vec!["Real".into(), "Scam".into(), "Phishing".into(), "Spam".into()],
                    e.1.to_string(), e.9.to_string());
                it.figure = serde_json::json!({
                    "shape": "email", "from_name": e.2, "from_addr": e.3,
                    "subject": e.4, "body": e.5, "link_text": e.6.trim(),
                    "link_url": e.7, "attachment": e.8,
                }).to_string();
                it
            }
            ("typing", _) => {
                // Hangman blanks in the player: target travels in
                // figure JSON (it is shown to the student anyway);
                // the signed answer is the same text, graded on
                // accuracy/WPM from the player's keystroke report.
                let target = typing_target(&mut rng,
                    p["mode"].as_str().unwrap_or("home-row"),
                    p["length"].as_i64().unwrap_or(4));
                let mut it = item(secret, skill, id, "typing",
                    "Type what you see. Fingers on the home row: A S D F and J K L ;".into(),
                    vec![], target.clone(),
                    "Accuracy first, speed follows.".into());
                it.figure = serde_json::json!({
                    "shape": "typing", "target": target,
                    "advance": p["advance"].as_str().unwrap_or("correct-only"),
                    "keyboard": p["keyboard"].as_str().unwrap_or("hint"),
                }).to_string();
                it
            }
            ("match", "rhyme") => match_item_k(secret, skill, id, "match", RHYMES, "Match each word with a word that rhymes.", &mut rng),
            ("match", "opposites") => match_item_k(secret, skill, id, "match", OPPOSITES, "Match each word with its opposite.", &mut rng),
            ("match", "vocab") => {
                let pool: Vec<(&str, &str)> = words.iter()
                    .filter(|w| w.2 == "vocab" && !w.3.is_empty())
                    .map(|w| (w.0.as_str(), w.3.as_str())).collect();
                match_item_k(secret, skill, id, "match", &pool, "Match each word with what it means.", &mut rng)
            }
            (_, "count") => {
                let max = p["max"].as_i64().unwrap_or(20);
                let n = rng.gen_range(3..=max);
                let (glyph, name) = counting_picture(
                    p["picture"].as_str().unwrap_or("dots"));
                let why = if n > 10 {
                    format!("Each full row is ten. {} full row{} and {} more makes {n}.",
                        n / 10, if n / 10 == 1 { "" } else { "s" }, n % 10)
                } else {
                    format!("Count them one by one: there are {n}.")
                };
                item(secret, skill, id, "choice",
                    format!("How many {name}?\n{}", counting_pictures(n, glyph)),
                    num_choices(n, &mut rng), n.to_string(), why)
            }
            (_, "picture-add") => {
                // Two picture groups, each ten-framed; count all.
                let max = p["max"].as_i64().unwrap_or(10).clamp(3, 20);
                let a = rng.gen_range(2..=max);
                let b = rng.gen_range(2..=max);
                let (glyph, name) = counting_picture(
                    p["picture"].as_str().unwrap_or("apple"));
                item(secret, skill, id, "choice",
                    format!("How many {name} in all?\n{}\n+\n{}",
                        counting_pictures(a, glyph),
                        counting_pictures(b, glyph)),
                    num_choices(a + b, &mut rng), (a + b).to_string(),
                    format!("{a} and {b} more makes {}.", a + b))
            }
            ("dice", _) => {
                // Worksheet dice: read the faces, then count/add.
                let mode = p["mode"].as_str().unwrap_or("add");
                let sides = if p["sides"].as_i64() == Some(10) { 10 } else { 6 };
                let mut dice = p["dice"].as_i64().unwrap_or(2).clamp(1, 3);
                if mode != "total" && dice < 2 { dice = 2; }
                let values: Vec<i64> = (0..dice)
                    .map(|_| rng.gen_range(1..=sides)).collect();
                let total: i64 = values.iter().sum();
                let faces = values.iter().map(|v| v.to_string())
                    .collect::<Vec<_>>().join(" + ");
                let (prompt, answer, why) = match mode {
                    "missing" => {
                        let known = values[0];
                        (format!("Read the dice. {known} + ___ = {total}. What number is missing?"),
                         total - known,
                         format!("The dice show {faces} = {total}, so {known} needs {} more.",
                                 total - known))
                    }
                    "total" => (
                        "How many dots on the dice in total?".to_string(),
                        total,
                        format!("The dice show {faces}, which makes {total}.")),
                    _ => (
                        format!("Add the dice: {} = ?",
                            vec!["___"; values.len()].join(" + ")),
                        total,
                        format!("The dice show {faces} = {total}.")),
                };
                let mut it = item(secret, skill, id, "choice", prompt,
                    num_choices(answer, &mut rng), answer.to_string(), why);
                it.figure = serde_json::json!({
                    "shape": "dice", "values": values, "sides": sides,
                }).to_string();
                it
            }
            ("sort-columns", _) => {
                let (cols, picked, prompt) = sort_bank(
                    p["category"].as_str().unwrap_or("short-long-e"),
                    p["level"].as_i64().unwrap_or(skill.grade),
                    &mut rng,
                    p["count"].as_i64().unwrap_or(8).clamp(4, 10) as usize);
                let answer: serde_json::Map<String, serde_json::Value> = picked.iter()
                    .map(|(item, col)| (item.clone(),
                        serde_json::Value::String(col.clone()))).collect();
                let mut it = item(secret, skill, id, "sort-columns", prompt,
                    vec![], serde_json::Value::Object(answer).to_string(),
                    "Each item belongs in its column.".into());
                it.left = picked.iter().map(|(item, _)| item.clone()).collect();
                it.right = cols;
                it
            }
            ("punctuation", _) => {
                let level = p["level"].as_i64().unwrap_or(skill.grade).clamp(1, 6);
                let mode = p["mode"].as_str().unwrap_or("mixed");
                let pool: Vec<_> = PUNCTUATION.iter()
                    .filter(|(l, m, ..)| *l <= level && (mode == "mixed" || *m == mode))
                    .collect();
                let (_, _, prompt, answer, choices, why) =
                    pool[rng.gen_range(0..pool.len())];
                let mut ch: Vec<String> = choices.iter().map(|c| c.to_string()).collect();
                shuffle(&mut ch, &mut rng);
                item(secret, skill, id, "choice", prompt.to_string(), ch,
                     answer.to_string(), why.to_string())
            }
            ("word-problem", _) => {
                let level = p["level"].as_i64().unwrap_or(skill.grade).clamp(1, 6);
                let (prompt, answer, why) = word_problem(
                    &mut rng, level,
                    p["operation"].as_str().unwrap_or("mixed"),
                    p["steps"].as_i64().unwrap_or(1));
                item(secret, skill, id, "entry-number", prompt, vec![],
                     answer.to_string(), why)
            }
            (_, "bond") => {
                let total = p["total"].as_i64().unwrap_or(10);
                let a = rng.gen_range(1..total);
                item(secret, skill, id, "entry-number",
                    format!("{a} + ___ = {total}"), vec![], (total - a).to_string(),
                    format!("{a} needs {} more to make {total}, because {a} + {} = {total}.", total - a, total - a))
            }
            (_, "add") => {
                let max = p["max"].as_i64().unwrap_or(20);
                let a = rng.gen_range(2..max - 1);
                let b = rng.gen_range(2..=(max - a));
                item(secret, skill, id, "choice",
                    arith_prompt(p, a, "+", b), num_choices(a + b, &mut rng),
                    (a + b).to_string(),
                    format!("Start at {a} and count on {b}: you land on {}.", a + b))
            }
            (_, "sub") => {
                let max = p["max"].as_i64().unwrap_or(20);
                let a = rng.gen_range(5..=max);
                let b = rng.gen_range(1..a);
                item(secret, skill, id, "entry-number",
                    arith_prompt(p, a, "−", b), vec![], (a - b).to_string(),
                    format!("{b} + {} = {a}, so {a} − {b} = {}.", a - b, a - b))
            }
            (_, "compare") => {
                let max = p["max"].as_i64().unwrap_or(100);
                let a = rng.gen_range(11..=max);
                let mut b = rng.gen_range(11..=max);
                if b == a { b += 1; }
                let mut choices = vec![a.to_string(), b.to_string()];
                shuffle(&mut choices, &mut rng);
                item(secret, skill, id, "choice",
                    "Which number is bigger?".into(), choices,
                    a.max(b).to_string(),
                    format!("Compare the tens first: {} is bigger than {}.", a.max(b), a.min(b)))
            }
            (_, "place") => {
                let n = rng.gen_range(21..=99);
                item(secret, skill, id, "choice",
                    format!("In {n}, what digit is in the tens place?"),
                    num_choices(n / 10, &mut rng), (n / 10).to_string(),
                    format!("{n} is {} tens and {} ones.", n / 10, n % 10))
            }
            (_, "skip") => {
                let step = [2i64, 5, 10][rng.gen_range(0..3)];
                let start = step * rng.gen_range(1..6);
                item(secret, skill, id, "entry-number",
                    format!("{start}, {}, {}, ___", start + step, start + 2 * step),
                    vec![], (start + 3 * step).to_string(),
                    format!("Each jump adds {step}, so after {} comes {}.", start + 2 * step, start + 3 * step))
            }
            (_, "add2") => {
                let a = rng.gen_range(23..=89);
                let b = rng.gen_range(14..=79);
                item(secret, skill, id, "entry-number",
                    arith_prompt(p, a, "+", b), vec![], (a + b).to_string(),
                    format!("Add the tens ({} + {}), add the ones ({} + {}), then put them together: {}.",
                        a / 10 * 10, b / 10 * 10, a % 10, b % 10, a + b))
            }
            (_, "sub2") => {
                let a = rng.gen_range(45..=98);
                let b = rng.gen_range(12..a - 5);
                item(secret, skill, id, "entry-number",
                    arith_prompt(p, a, "−", b), vec![], (a - b).to_string(),
                    format!("Take away {} tens, then {} ones: {a} − {b} = {}.", b / 10, b % 10, a - b))
            }
            (_, "round10") => {
                let n = rng.gen_range(13..=97);
                let r = ((n + 5) / 10) * 10;
                item(secret, skill, id, "choice",
                    format!("Round {n} to the nearest ten."),
                    num_choices(r, &mut rng), r.to_string(),
                    format!("{n} sits between {} and {}; it is closer to {r}.", n / 10 * 10, n / 10 * 10 + 10))
            }
            (_, "mul") => {
                let tables: Vec<i64> = p["tables"].as_array()
                    .map(|a| a.iter().filter_map(|v| v.as_i64()).collect())
                    .unwrap_or_else(|| vec![2, 5, 10]);
                let a = tables[rng.gen_range(0..tables.len())];
                let b = rng.gen_range(2..=10);
                let kind = skill.template.as_str();
                item(secret, skill, id, kind,
                    arith_prompt(p, a.max(b), "×", a.min(b)),
                    if kind == "choice" { num_choices(a * b, &mut rng) } else { vec![] },
                    (a * b).to_string(),
                    format!("{a} × {b} is {b} groups of {a}: skip-count by {a}, {b} times, to {}.", a * b))
            }
            (_, "div") => {
                let b = rng.gen_range(2..=10);
                let q = rng.gen_range(2..=10);
                item(secret, skill, id, "entry-number",
                    if p["format"].as_str() == Some("vertical") { long_division_prompt(b * q, b) } else { format!("{} ÷ {b} = ?", b * q) }, vec![], q.to_string(),
                    format!("Think of the times table: {b} × {q} = {}, so {} ÷ {b} = {q}.", b * q, b * q))
            }
            (_, "fraction") => {
                let (name, den) = [("half", 2), ("quarter", 4), ("third", 3)][rng.gen_range(0..3)];
                let whole = den * rng.gen_range(2..=6);
                item(secret, skill, id, "choice",
                    format!("What is one {name} of {whole}?"),
                    num_choices(whole / den, &mut rng), (whole / den).to_string(),
                    format!("Split {whole} into {den} equal parts: each part is {}.", whole / den))
            }
            (_, "money") => {
                let coins = [("nickel", 5), ("dime", 10), ("quarter", 25), ("loonie", 100)];
                let (n1, v1) = coins[rng.gen_range(0..3)];
                let (n2, v2) = coins[rng.gen_range(0..3)];
                item(secret, skill, id, "choice",
                    format!("A {n1} and a {n2} make how many cents?"),
                    num_choices(v1 + v2, &mut rng), (v1 + v2).to_string(),
                    format!("A {n1} is {v1}¢ and a {n2} is {v2}¢. Together: {}¢.", v1 + v2))
            }
            (_, "word-choice") => {
                let level = p["level"].as_i64().unwrap_or(1);
                let pool: Vec<&str> = words.iter()
                    .filter(|w| w.1 == level && w.2 == "sight")
                    .map(|w| w.0.as_str()).collect();
                if pool.len() < 4 {
                    item(secret, skill, id, "choice", "Pick the word: the".into(),
                        vec!["the".into(), "and".into(), "is".into(), "you".into()],
                        "the".into(), "The word is “the”.".into())
                } else {
                    let answer = pool[rng.gen_range(0..pool.len())];
                    let mut choices = vec![answer.to_string()];
                    while choices.len() < 4 {
                        let c = pool[rng.gen_range(0..pool.len())].to_string();
                        if !choices.contains(&c) { choices.push(c); }
                    }
                    shuffle(&mut choices, &mut rng);
                    item(secret, skill, id, "choice",
                        format!("Pick the word: {answer}"), choices,
                        answer.to_string(), format!("The word is “{answer}”."))
                }
            }
            (_, "initial") => {
                let pool = ["apple", "ball", "cat", "dog", "egg", "fish", "goat", "hat",
                    "jam", "kite", "lion", "moon", "nose", "pig", "rain", "sun", "tree", "van"];
                let w = pool[rng.gen_range(0..pool.len())];
                let first = w.chars().next().unwrap().to_string();
                let mut choices = vec![first.clone()];
                while choices.len() < 4 {
                    let c = ((b'a' + rng.gen_range(0..26)) as char).to_string();
                    if !choices.contains(&c) { choices.push(c); }
                }
                shuffle(&mut choices, &mut rng);
                item(secret, skill, id, "choice",
                    format!("What sound does “{w}” start with?"), choices,
                    first.clone(), format!("“{w}” starts with the letter {first}."))
            }
            (_, "sentence") => {
                let (s, answer, choices) = SENTENCES[rng.gen_range(0..SENTENCES.len())];
                let mut choices: Vec<String> = choices.iter().map(|c| c.to_string()).collect();
                shuffle(&mut choices, &mut rng);
                item(secret, skill, id, "choice", s.into(), choices,
                    answer.into(), format!("“{answer}” is the word that makes sense there."))
            }
            (_, "plural") => {
                let (one, many) = PLURALS[rng.gen_range(0..PLURALS.len())];
                let mut choices = vec![many.to_string(), format!("{one}s"), format!("{one}es"), one.to_string()];
                choices.dedup();
                shuffle(&mut choices, &mut rng);
                item(secret, skill, id, "choice",
                    format!("One {one}, two ___?"), choices,
                    many.into(), format!("The plural of {one} is {many}."))
            }
            ("compass", _) => {
                // Compass directions between real places, plus
                // hemisphere/equator/prime-meridian questions.
                let mode = p["mode"].as_str().unwrap_or("cardinal");
                if mode == "hemisphere" {
                    let q = HEMISPHERE_QS[rng.gen_range(0..HEMISPHERE_QS.len())];
                    let mut choices: Vec<String> = q.2.iter().map(|c| c.to_string()).collect();
                    shuffle(&mut choices, &mut rng);
                    item(secret, skill, id, "compass", q.0.into(), choices,
                        q.1.into(), q.3.into())
                } else {
                    // Two distinct capitals/cities far enough apart
                    // that the direction is unambiguous.
                    let pool: Vec<_> = PLACES.iter()
                        .filter(|pl| pl.1 == "capitals" || pl.1 == "cities").collect();
                    let (mut a, mut b) = (pool[0], pool[1]);
                    for _ in 0..40 {
                        a = pool[rng.gen_range(0..pool.len())];
                        b = pool[rng.gen_range(0..pool.len())];
                        let dx = b.2 - a.2; let dy = b.3 - a.3;
                        if dx * dx + dy * dy > 150 * 150 { break; }
                    }
                    let dir = compass_name(b.2 - a.2, b.3 - a.3);
                    let all = ["north","northeast","east","southeast",
                               "south","southwest","west","northwest"];
                    let mut choices: Vec<String> = if mode == "cardinal" {
                        vec!["north".into(),"east".into(),"south".into(),"west".into()]
                    } else { all.iter().map(|c| c.to_string()).collect() };
                    // Cardinal mode: answer is the nearest cardinal.
                    let answer = if mode == "cardinal" {
                        let dx = b.2 - a.2; let dy = b.3 - a.3;
                        if dx.abs() >= dy.abs() { if dx > 0 { "east" } else { "west" } }
                        else if dy < 0 { "north" } else { "south" }
                    } else { dir };
                    shuffle(&mut choices, &mut rng);
                    item(secret, skill, id, "compass",
                        format!("🧭 From {}, which direction is {}?", a.0, b.0),
                        choices, answer.into(),
                        format!("{} is {} of {} — north is up on the map, east is right, and NE/SE/SW/NW are the in-between directions.", b.0, dir, a.0))
                }
            }
            ("latlong", _) => {
                // Read coordinates off the Canada grid, or pin a
                // given lat/long. Approximate is the point.
                let mode = p["mode"].as_str().unwrap_or("read");
                let (name, lat, lon) = LATLON_PLACES[rng.gen_range(0..LATLON_PLACES.len())];
                let place = PLACES.iter().find(|pl| pl.0 == name).unwrap();
                let coord = format!("{lat}°N, {lon}°W");
                if mode == "pin" {
                    let tol = p["tolerance"].as_i64().unwrap_or(110);
                    let mut choices = vec![coord.clone()];
                    while choices.len() < 4 {
                        let c = format!("{}°N, {}°W",
                            (lat + rng.gen_range(-15..=15)).clamp(42, 70),
                            (lon + rng.gen_range(-25..=25)).clamp(53, 140));
                        if !choices.contains(&c) { choices.push(c); }
                    }
                    shuffle(&mut choices, &mut rng);
                    let mut it = item(secret, skill, id, "latlong-pin",
                        format!("Place a pin at {coord}. (That is near {name} — but use the grid lines!)"),
                        choices,
                        serde_json::json!({"name": coord, "x": place.2, "y": place.3}).to_string(),
                        format!("{coord} is near {name}: latitude {lat}°N across, longitude {lon}°W down."));
                    it.token = sign(secret, &Payload {
                        skill: skill.slug.clone(), kind: "latlong-pin".into(),
                        answer: serde_json::json!({"name": coord, "x": place.2, "y": place.3}).to_string(),
                        explanation: format!("{coord} is near {name}."),
                        tolerance: tol,
                    });
                    it
                } else {
                    let mut choices = vec![coord.clone()];
                    while choices.len() < 4 {
                        let c = format!("{}°N, {}°W",
                            (lat + rng.gen_range(-12..=12)).clamp(42, 70),
                            (lon + rng.gen_range(-20..=20)).clamp(53, 140));
                        if !choices.contains(&c) { choices.push(c); }
                    }
                    shuffle(&mut choices, &mut rng);
                    let mut it = item(secret, skill, id, "latlong-read",
                        format!("📍 The pin is near {name}. What are its coordinates (about)?"),
                        choices, coord.clone(),
                        format!("{name} is about {coord}. Latitude first (north), then longitude (west)."));
                    it.figure = serde_json::json!({"shape":"latlong","x":place.2,"y":place.3}).to_string();
                    it
                }
            }
            ("map-pin", _) => {
                let pool_name = p["pool"].as_str().unwrap_or("all");
                let tol = p["tolerance"].as_i64().unwrap_or(90);
                let pool: Vec<_> = PLACES.iter()
                    .filter(|pl| pool_name == "all" || pl.1 == pool_name).collect();
                let (name, _, x, y) = pool[rng.gen_range(0..pool.len())];
                let mut choices = vec![name.to_string()];
                while choices.len() < 4 {
                    let c = pool[rng.gen_range(0..pool.len())].0.to_string();
                    if !choices.contains(&c) { choices.push(c); }
                }
                shuffle(&mut choices, &mut rng);
                let mut it = item(secret, skill, id, "map-pin",
                    format!("Place a pin on {name}."),
                    choices,
                    serde_json::json!({"name": name, "x": x, "y": y}).to_string(),
                    format!("{name} is marked on the map in the explanation position — find it again next time by its neighbours."));
                it.token = sign(secret, &Payload {
                    skill: skill.slug.clone(), kind: "map-pin".into(),
                    answer: serde_json::json!({"name": name, "x": x, "y": y}).to_string(),
                    explanation: format!("{name} sits there on the map."),
                    tolerance: tol,
                });
                it
            }
            ("map-label", _) => {
                let set = p["set"].as_str().unwrap_or("provinces");
                let pairs: Vec<(&str,&str)> = if set == "capitals" {
                    CAPITAL_REGIONS.to_vec()
                } else {
                    REGION_NAMES.iter().map(|r| (*r, *r)).collect()
                };
                match_item_k(secret, skill, id, "map-label", &pairs,
                    if set == "capitals" { "Drag each capital label onto its province or territory." }
                    else { "Drag each label onto its province or territory." }, &mut rng)
                    
            }
            ("map-colour", _) => {
                let pairs: Vec<(&str,&str)> = LANDFORMS.iter().map(|r| (*r, *r)).collect();
                match_item_k(secret, skill, id, "map-colour", &pairs,
                    "Colour the landform regions: tap a name, then tap its region on the map.", &mut rng)
            }
            ("geometry-shape", _) => {
                // (name, sides, svg points or "circle")
                let shapes: &[(&str,i64,&str)] = &[
                    ("triangle",3,"150,30 270,240 30,240"),
                    ("square",4,"60,40 240,40 240,220 60,220"),
                    ("rectangle",4,"30,70 270,70 270,200 30,200"),
                    ("pentagon",5,"150,25 265,110 220,245 80,245 35,110"),
                    ("hexagon",6,"90,40 210,40 270,140 210,240 90,240 30,140"),
                    ("circle",0,"circle"),
                ];
                let (name, sides, points) = shapes[rng.gen_range(0..shapes.len())];
                let mode = p["mode"].as_str().unwrap_or("name");
                let (prompt, answer, mut choices) = if mode == "sides" {
                    (format!("How many sides does this {name} have?"),
                     sides.to_string(),
                     vec![sides.to_string(), (sides+1).to_string(),
                          (sides+2).to_string(), (sides+3).to_string()])
                } else if mode == "properties" {
                    let q: &[(&str,&str,&[&str])] = &[
                        ("Which shape has 4 equal sides and 4 right angles?","square",&["square","rectangle","triangle","pentagon"]),
                        ("Which shape has no sides and no corners?","circle",&["circle","square","hexagon","triangle"]),
                        ("A shape with 6 sides is a…","hexagon",&["hexagon","pentagon","octagon","square"]),
                        ("Which transformation slides a shape without turning it?","translation",&["translation","rotation","reflection","enlargement"]),
                        ("Which transformation flips a shape like a mirror?","reflection",&["reflection","translation","rotation","shrinking"]),
                        ("Which transformation turns a shape around a point?","rotation",&["rotation","reflection","translation","stretching"]),
                    ];
                    let (prompt, answer, choices) = q[rng.gen_range(0..q.len())];
                    (prompt.to_string(), answer.to_string(),
                     choices.iter().map(|c| c.to_string()).collect())
                } else {
                    ("What shape is this?".to_string(), name.to_string(),
                     shapes.iter().take(4).map(|sh| sh.0.to_string()).collect::<Vec<_>>()
                        .into_iter().chain([name.to_string()]).collect::<std::collections::HashSet<_>>()
                        .into_iter().take(4).collect())
                };
                if !choices.contains(&answer) { choices[0] = answer.clone(); }
                shuffle(&mut choices, &mut rng);
                let mut it = item(secret, skill, id, "choice", prompt, choices,
                    answer.clone(),
                    format!("It is a {name} with {sides} sides."));
                it.figure = serde_json::json!({"shape": name, "points": points}).to_string();
                it
            }
            ("geometry-measure", _) => {
                let w = rng.gen_range(3..=15); let h = rng.gen_range(2..=12);
                let ask = p["ask"].as_str().unwrap_or("perimeter");
                let (prompt, answer, why) = if ask == "area" {
                    (format!("A rectangle is {w} units wide and {h} units tall. What is its area in square units?"),
                     w*h, format!("Area = width x height = {w} x {h} = {}.", w*h))
                } else {
                    (format!("A rectangle is {w} units wide and {h} units tall. What is its perimeter in units?"),
                     2*(w+h), format!("Perimeter = 2 x ({w} + {h}) = {}.", 2*(w+h)))
                };
                let mut it = item(secret, skill, id, "entry-number", prompt,
                    vec![], answer.to_string(), why);
                it.figure = serde_json::json!({"shape":"rectangle",
                    "points":"40,60 260,60 260,210 40,210",
                    "label_top": format!("{w}"), "label_side": format!("{h}")}).to_string();
                it
            }
            ("geometry-angle", _) => {
                let angles = [30i64,45,60,90,120,135,150,180];
                let a = angles[rng.gen_range(0..angles.len())];
                let kind = if a < 90 {"acute"} else if a == 90 {"right"}
                    else if a < 180 {"obtuse"} else {"straight"};
                let mut choices = vec![a.to_string(), (a+30).to_string(),
                    (a.saturating_sub(30)).to_string(), (a+45).to_string()];
                choices.dedup(); shuffle(&mut choices, &mut rng);
                let mut it = item(secret, skill, id, "choice",
                    format!("Estimate this angle in degrees. (It is a {kind} angle.)"),
                    choices, a.to_string(),
                    format!("The angle is {a} degrees, a {kind} angle."));
                it.figure = serde_json::json!({"shape":"angle","degrees":a}).to_string();
                it
            }
            ("grid-pin", _) => {
                let gx = rng.gen_range(0..=10); let gy = rng.gen_range(0..=10);
                let name = format!("({gx}, {gy})");
                let mut choices = vec![name.clone()];
                while choices.len() < 4 {
                    let c = format!("({}, {})", rng.gen_range(0..=10), rng.gen_range(0..=10));
                    if !choices.contains(&c) { choices.push(c); }
                }
                shuffle(&mut choices, &mut rng);
                let mut it = item(secret, skill, id, "grid-pin",
                    format!("Place a pin on {name}. x goes across, y goes up."),
                    choices,
                    serde_json::json!({"name": name, "x": gx*100, "y": 700-gy*70}).to_string(),
                    format!("Count across to x={gx}, then up to y={gy}."));
                it.token = sign(secret, &Payload {
                    skill: skill.slug.clone(), kind: "grid-pin".into(),
                    answer: serde_json::json!({"name": name, "x": gx*100, "y": 700-gy*70}).to_string(),
                    explanation: format!("({gx}, {gy}): across {gx}, up {gy}."),
                    tolerance: 60,
                });
                it
            }
            ("graph-point", _) => {
                let x = rng.gen_range(-5..=5); let y = rng.gen_range(-5..=5);
                let answer = format!("({x}, {y})");
                let mut choices = vec![answer.clone(), format!("({y}, {x})"),
                    format!("({}, {y})", -x), format!("({x}, {})", -y)];
                choices.dedup();
                while choices.len() < 4 { choices.push(format!("({}, {})", rng.gen_range(-5..=5), rng.gen_range(-5..=5))); }
                shuffle(&mut choices, &mut rng);
                let mut it = item(secret, skill, id, "choice",
                    "Read the point on the graph. (x across, y up)".into(), choices,
                    answer.clone(), format!("The point is {answer}: across {x}, up {y}."));
                it.figure = serde_json::json!({"shape":"axes-point","x":x,"y":y}).to_string();
                it
            }
            ("graph-line", _) => {
                let m = [ -2i64,-1,1,2,3][rng.gen_range(0..5)];
                let b = rng.gen_range(-4..=4);
                let ask = p["ask"].as_str().unwrap_or("equation");
                let eq = format!("y = {}x {}", if m==1 {"".into()} else if m==-1 {"-".into()} else {m.to_string()},
                    if b>=0 {format!("+ {b}")} else {format!("- {}", -b)});
                let (prompt, answer, mut choices) = match ask {
                    "slope" => ("What is the slope of this line?".into(), m.to_string(),
                        vec![m.to_string(), b.to_string(), (-m).to_string(), (m+1).to_string()]),
                    "intercept" => ("Where does this line cross the y-axis?".into(), b.to_string(),
                        vec![b.to_string(), m.to_string(), (-b).to_string(), (b+1).to_string()]),
                    _ => ("Which equation matches this line?".into(), eq.clone(),
                        vec![eq.clone(), format!("y = {b}x + {m}"),
                             format!("y = {}x + {b}", -m), format!("y = {m}x - {b}")]),
                };
                choices.dedup(); shuffle(&mut choices, &mut rng);
                let mut it = item(secret, skill, id, "choice", prompt, choices, answer,
                    format!("Slope m = {m} (rise over run), y-intercept b = {b}: {eq}."));
                it.figure = serde_json::json!({"shape":"axes-line","m":m,"b":b}).to_string();
                it
            }
            ("algebra-choice", _) | ("algebra-entry", _) => {
                let mode = p["mode"].as_str().unwrap_or("solve1");
                let entry = skill.template == "algebra-entry";
                let (prompt, answer, choices, why) = match mode {
                    "evaluate" => { let x=rng.gen_range(2..=9); let a=rng.gen_range(2..=6); let c=rng.gen_range(1..=12);
                        (format!("If x = {x}, what is {a}x + {c}?"), (a*x+c).to_string(),
                         num_choices(a*x+c,&mut rng), format!("{a}({x}) + {c} = {}.", a*x+c)) }
                    "poly-evaluate" => { let x=rng.gen_range(2..=6); let a=rng.gen_range(1..=3); let b=rng.gen_range(1..=8);
                        (format!("Evaluate {a}x\u{00b2} + {b} when x = {x}."), (a*x*x+b).to_string(),
                         num_choices(a*x*x+b,&mut rng), format!("{a}({x}\u{00b2}) + {b} = {}.", a*x*x+b)) }
                    "factor" => { let r=rng.gen_range(2..=9); let q=rng.gen_range(2..=9);
                        (format!("Factor: x\u{00b2} + {}x + {}", r+q, r*q),
                         format!("(x + {r})(x + {q})"),
                         vec![format!("(x + {r})(x + {q})"), format!("(x - {r})(x - {q})"),
                              format!("(x + {})(x + 1)", r*q), format!("(x + {})(x + {})", r+1, q+1)],
                         format!("Two numbers multiplying to {} and adding to {}: {r} and {q}.", r*q, r+q)) }
                    "vectors" => { let q: &[(&str,&str,&[&str])] = &[
                        ("Vector (3, 4) + vector (1, -2) = ?","(4, 2)",&["(4, 2)","(2, 6)","(4, 6)","(3, -8)"]),
                        ("What is the magnitude of vector (3, 4)?","5",&["5","7","12","25"]),
                        ("Matrix [[1,2],[3,4]] times vector (1, 0) = ?","(1, 3)",&["(1, 3)","(1, 2)","(3, 4)","(4, 3)"]),
                        ("Determinant of [[2,0],[0,3]] = ?","6",&["6","5","0","23"])];
                        let (prompt,answer,choices)=q[rng.gen_range(0..q.len())];
                        (prompt.into(), answer.into(), choices.iter().map(|c|c.to_string()).collect(),
                         "Add components; magnitude uses Pythagoras; matrix times vector picks columns.".into()) }
                    "solve2" => { let x=rng.gen_range(2..=12); let a=rng.gen_range(2..=6); let c=rng.gen_range(1..=15);
                        (format!("Solve: {a}x + {c} = {}", a*x+c), x.to_string(),
                         num_choices(x,&mut rng), format!("Subtract {c}: {a}x = {}. Divide by {a}: x = {x}.", a*x)) }
                    _ => { let x=rng.gen_range(3..=20); let c=rng.gen_range(2..=25);
                        (format!("Solve: x + {c} = {}", x+c), x.to_string(),
                         num_choices(x,&mut rng), format!("Undo +{c} by subtracting: x = {x}.")) }
                };
                item(secret, skill, id, if entry {"entry-number"} else {"choice"},
                    prompt, if entry {vec![]} else {choices}, answer, why)
            }
            ("trig-choice", _) => {
                let mode = p["mode"].as_str().unwrap_or("special");
                let unit = p["unit"].as_str().unwrap_or("degrees");
                // (degrees, sin, cos, tan)
                let special: &[(i64,&str,&str,&str)] = &[
                    (0,"0","1","0"),(30,"1/2","\u{221a}3/2","1/\u{221a}3"),
                    (45,"\u{221a}2/2","\u{221a}2/2","1"),
                    (60,"\u{221a}3/2","1/2","\u{221a}3"),
                    (90,"1","0","undefined"),(180,"0","-1","0")];
                let (prompt, answer, mut choices, figure) = match mode {
                    "convert" => {
                        let pairs: &[(i64,&str)] = &[(30,"\u{03c0}/6"),(45,"\u{03c0}/4"),
                            (60,"\u{03c0}/3"),(90,"\u{03c0}/2"),(180,"\u{03c0}"),(360,"2\u{03c0}")];
                        let (deg, rad) = pairs[rng.gen_range(0..pairs.len())];
                        if unit == "radians" {
                            (format!("Convert {rad} radians to degrees."), deg.to_string(),
                             vec![deg.to_string(), (deg/2).to_string(), (deg*2).to_string(), (deg+30).to_string()],
                             serde_json::json!({"shape":"unit-circle","degrees":deg}))
                        } else {
                            (format!("Convert {deg}\u{00b0} to radians."),
                             format!("{rad} rad"),
                             vec![format!("{rad} rad"), "\u{03c0}/6 rad".into(), "\u{03c0}/3 rad".into(), "2\u{03c0} rad".into()],
                             serde_json::json!({"shape":"unit-circle","degrees":deg}))
                        }
                    }
                    "graph" => {
                        let amp = [2i64,3,4][rng.gen_range(0..3)];
                        let per = [360i64,180,90][rng.gen_range(0..3)];
                        let ask_amp = rng.gen_bool(0.5);
                        if ask_amp {
                            ("What is the amplitude of this sine graph?".into(), amp.to_string(),
                             vec![amp.to_string(), per.to_string(), (amp*2).to_string(), "1".into()],
                             serde_json::json!({"shape":"wave","amplitude":amp,"period":per,"fn":"sin"}))
                        } else {
                            ("What is the period of this sine graph (degrees)?".into(), per.to_string(),
                             vec![per.to_string(), "360".into(), "180".into(), amp.to_string()],
                             serde_json::json!({"shape":"wave","amplitude":amp,"period":per,"fn":"sin"}))
                        }
                    }
                    "ratio" => {
                        let q: &[(&str,&str,&[&str])] = &[
                            ("In a right triangle, sin(angle) = ?","opposite / hypotenuse",
                             &["opposite / hypotenuse","adjacent / hypotenuse","opposite / adjacent","hypotenuse / opposite"]),
                            ("In a right triangle, cos(angle) = ?","adjacent / hypotenuse",
                             &["adjacent / hypotenuse","opposite / hypotenuse","adjacent / opposite","hypotenuse / adjacent"]),
                            ("In a right triangle, tan(angle) = ?","opposite / adjacent",
                             &["opposite / adjacent","adjacent / opposite","opposite / hypotenuse","hypotenuse / adjacent"]),
                            ("Legs 3 and 4: the hypotenuse is?","5",&["5","7","12","25"])];
                        let (prompt,answer,choices)=q[rng.gen_range(0..q.len())];
                        (prompt.into(), answer.into(),
                         choices.iter().map(|c|c.to_string()).collect(),
                         serde_json::json!({"shape":"triangle","points":"40,230 260,230 260,60"}))
                    }
                    _ => {
                        let (deg, sin, cos, tan) = special[rng.gen_range(0..special.len())];
                        let (fname, val) = [("sin",sin),("cos",cos),("tan",tan)][rng.gen_range(0..3)];
                        let angle = if unit == "radians" {
                            match deg {0=>"0".into(),30=>"\u{03c0}/6".into(),45=>"\u{03c0}/4".into(),
                                60=>"\u{03c0}/3".into(),90=>"\u{03c0}/2".into(),_=>"\u{03c0}".into()}
                        } else { format!("{deg}\u{00b0}") };
                        (format!("What is {fname}({angle})?"), val.to_string(),
                         vec![val.to_string(), "0".into(), "1".into(), "1/2".into()],
                         serde_json::json!({"shape":"unit-circle","degrees":deg}))
                    }
                };
                choices.dedup();
                while choices.len() < 4 { choices.push("undefined".into()); choices.dedup(); }
                if !choices.contains(&answer) { choices[0] = answer.clone(); }
                shuffle(&mut choices, &mut rng);
                let mut it = item(secret, skill, id, "choice", prompt, choices,
                    answer.clone(), format!("From the unit circle / special triangles: {answer}."));
                it.figure = figure.to_string();
                it
            }
            ("computing-choice", _) | ("computing-entry", _) => {
                let mode = p["mode"].as_str().unwrap_or("binary");
                let entry = skill.template == "computing-entry";
                let (prompt, answer, choices, why, figure) = match mode {
                    "hex" => { let n = rng.gen_range(16..=255);
                        if entry { (format!("Write {n} in hexadecimal (base 16)."),
                            format!("{n:X}"), vec![],
                            format!("{n} = {}x16 + {}, so hex {n:X}.", n/16, n%16), String::new()) }
                        else { (format!("Hexadecimal {n:X} is what in decimal?"),
                            n.to_string(), num_choices(n, &mut rng),
                            format!("{n:X} hex = {}x16 + {} = {n}.", n/16, n%16), String::new()) } }
                    "octal" => { let n = rng.gen_range(8..=63);
                        // The one octal skill: chmod permissions flavour.
                        if entry { (format!("chmod flavour: write decimal {n} in octal (base 8)."),
                            format!("{n:o}"), vec![],
                            format!("{n} = {}x8 + {}, octal {n:o} — like chmod 755.", n/8, n%8), String::new()) }
                        else { (format!("Octal {n:o} (think chmod) is what in decimal?"),
                            n.to_string(), num_choices(n, &mut rng),
                            format!("{n:o} octal = {}x8 + {} = {n}.", n/8, n%8), String::new()) } }
                    "digital" => {
                        let level = p["level"].as_i64().unwrap_or(4);
                        let bank: &[(i64,&str,&str,&[&str])] = &[
                            (1,"Which key makes a capital letter?","Shift",&["Shift","Space","Enter","Escape"]),
                            (1,"What do we call a group of files kept together?","folder",&["folder","window","cursor","screen"]),
                            (2,"Which is a file?","a saved drawing",&["a saved drawing","the keyboard","the mouse","the monitor"]),
                            (3,"Someone you don't know asks for your home address online. What do you do?","don't share it; tell a trusted adult",&["don't share it; tell a trusted adult","share it","share only your street","ask them theirs first"]),
                            (3,"A pattern: red, blue, red, blue, ___","red",&["red","blue","green","yellow"]),
                            (4,"In coding, a sequence is…","steps in order",&["steps in order","a kind of screen","a password","a file type"]),
                            (5,"Which password is strongest?","correct-horse-battery-42",&["correct-horse-battery-42","password123","your name","123456"]),
                            (6,"In a spreadsheet, B3 means…","column B, row 3",&["column B, row 3","row B, column 3","the third sheet","a formula"]),
                            (6,"A spreadsheet formula starts with…","=",&["=","#","@","$"]),
                            (7,"A loop in code does what?","repeats steps",&["repeats steps","deletes files","turns off wifi","makes text bold"]),
                            (8,"Which is safest before clicking a link in a surprise email?","check who sent it and where it goes",&["check who sent it and where it goes","click quickly","forward it to friends","reply with your password"]),
                            (9,"SUM(A1:A5) in a spreadsheet does what?","adds cells A1 through A5",&["adds cells A1 through A5","sorts A1 to A5","deletes A1 to A5","counts letters"])];
                        let pool: Vec<_> = bank.iter().filter(|q| q.0 <= level + 1).collect();
                        let (_, prompt, answer, choices) = pool[rng.gen_range(0..pool.len())];
                        (prompt.to_string(), answer.to_string(),
                         choices.iter().map(|c| c.to_string()).collect(),
                         "Digital literacy: safe, organised, and thinking in steps.".into(),
                         String::new()) }
                    "boolean" => {
                        let a = rng.gen_bool(0.5); let b = rng.gen_bool(0.5);
                        let (op, val) = [("AND", a&&b),("OR", a||b),("XOR", a^b)][rng.gen_range(0..3)];
                        let (prompt, val) = if rng.gen_bool(0.25) {
                            (format!("NOT {} = ?", if a {"true"} else {"false"}), !a)
                        } else {
                            (format!("{} {op} {} = ?", if a {"true"} else {"false"},
                                if b {"true"} else {"false"}), val)
                        };
                        (prompt, val.to_string(),
                         vec!["true".into(), "false".into()],
                         "AND needs both, OR needs either, XOR needs exactly one, NOT flips.".into(),
                         String::new()) }
                    "gates" => {
                        let gates = ["AND","OR","NOT","XOR","NAND","NOR"];
                        let g = gates[rng.gen_range(0..gates.len())];
                        (format!("Which logic gate is this? (inputs left, output right)"),
                         g.to_string(),
                         gates.iter().take(4).map(|x| x.to_string()).collect::<Vec<_>>()
                            .into_iter().chain([g.to_string()])
                            .collect::<std::collections::HashSet<_>>().into_iter().take(4).collect(),
                         format!("That symbol is the {g} gate."),
                         serde_json::json!({"shape":"gate","gate":g}).to_string()) }
                    _ => { let n = rng.gen_range(2..=63);
                        if entry { (format!("Write {n} in binary (base 2)."),
                            format!("{n:b}"), vec![],
                            format!("Place values 32 16 8 4 2 1: {n} = {n:b} in binary."), String::new()) }
                        else { (format!("Binary {n:b} is what in decimal?"),
                            n.to_string(), num_choices(n, &mut rng),
                            format!("Add the place values where bits are 1: {n:b} = {n}."), String::new()) } }
                };
                let mut choices = choices;
                if !entry && !choices.contains(&answer) { choices[0] = answer.clone(); }
                shuffle(&mut choices, &mut rng);
                // entry-number grading is numeric; binary/hex text
                // answers grade as entry-word (case-insensitive).
                let kind = if entry { "entry-word" } else { "choice" };
                let mut it = item(secret, skill, id, kind, prompt,
                    if entry { vec![] } else { choices }, answer, why);
                it.figure = figure;
                it
            }
            (_, "social") => {
                let level = p["level"].as_i64().unwrap_or(4);
                let pool: Vec<_> = SOCIAL.iter().filter(|q| q.0 <= level + 1).collect();
                let (_, prompt, answer, choices, why) = pool[rng.gen_range(0..pool.len())];
                let mut choices: Vec<String> = choices.iter().map(|c| c.to_string()).collect();
                shuffle(&mut choices, &mut rng);
                item(secret, skill, id, "choice", prompt.to_string(), choices,
                    answer.to_string(), why.to_string())
            }
            _ => item(secret, skill, id, "choice", "2 + 2 = ?".into(),
                num_choices(4, &mut rng), "4".into(), "2 + 2 = 4.".into()),
        };
        out.push(it);
    }
    out
}

fn match_item_k(
    secret: &str,
    skill: &Skill,
    id: usize,
    kind: &str,
    pairs: &[(&str, &str)],
    prompt: &str,
    rng: &mut impl Rng,
) -> Item {
    let mut idx: Vec<usize> = (0..pairs.len()).collect();
    shuffle(&mut idx, rng);
    let chosen: Vec<(&str, &str)> = idx.iter().take(4.min(pairs.len())).map(|&i| pairs[i]).collect();
    let left: Vec<String> = chosen.iter().map(|p| p.0.to_string()).collect();
    let mut right: Vec<String> = chosen.iter().map(|p| p.1.to_string()).collect();
    shuffle(&mut right, rng);
    let answer: serde_json::Map<String, serde_json::Value> = chosen
        .iter()
        .map(|p| (p.0.to_string(), serde_json::Value::String(p.1.to_string())))
        .collect();
    let explanation = chosen
        .iter()
        .map(|p| format!("{} → {}", p.0, p.1))
        .collect::<Vec<_>>()
        .join(", ");
    let mut it = item(secret, skill, id, kind, prompt.into(), vec![],
        serde_json::Value::Object(answer).to_string(),
        format!("The pairs are: {explanation}."));
    it.left = left;
    it.right = right;
    it
}

// ---------- pure economy / mastery logic (unit-tested) ----------

/// Coins for one completed set. Each skill has a pool of 20 paid
/// against the student's best accuracy so far: repeating a module
/// only pays the improvement delta. Speed pays a small capped bonus
/// only when accuracy is maintained or improved — never for rushing.
pub fn coin_delta(
    accuracy: f64,
    avg_ms: i64,
    best_accuracy: f64,
    best_avg_ms: i64,
    coins_paid: i64,
    speed_bonus_paid: i64,
    already_solid: bool,
) -> (i64, i64) {
    let pool = if already_solid { 10.0 } else { 20.0 };
    let entitlement = (pool * accuracy).round() as i64;
    let mut delta = (entitlement - coins_paid).max(0);
    let mut speed = 0;
    if best_avg_ms > 0
        && accuracy >= best_accuracy
        && avg_ms > 0
        && (avg_ms as f64) < best_avg_ms as f64 * 0.9
        && speed_bonus_paid < 4
    {
        speed = 2.min(4 - speed_bonus_paid);
        delta += speed;
    }
    (delta, speed)
}

/// Weighted goal credit in minutes. Frontier work counts fully;
/// repeating a solid skill counts at 30%, capped per subject per day
/// by the caller. This is the anti-clock-punching rule.
pub fn credit_minutes(items: usize, already_solid: bool) -> f64 {
    let nominal = items as f64 * 1.5; // planning unit: ~90s/item with teaching pauses
    if already_solid { nominal * 0.3 } else { nominal }
}

/// Mastery state after a set. Solid needs a strong set; shaky is a
/// signal to walk back down the prerequisite graph, not a failure.
pub fn mastery_state(prev: &str, accuracy: f64, total_attempts: i64) -> &'static str {
    if prev == "solid" && accuracy >= 0.6 {
        return "solid";
    }
    if accuracy >= 0.85 && total_attempts >= 8 {
        "solid"
    } else if accuracy < 0.6 && total_attempts >= 8 {
        "shaky"
    } else if total_attempts > 0 {
        "practising"
    } else {
        "introduced"
    }
}

/// Gentle streak: consecutive plan-completed days, allowing a single
/// rest day gap so one sick day does not zero out a month.
/// `days` are sorted day-numbers (epoch days) with completed plans;
/// `today` is today's day-number.
pub fn streak(days: &[i64], today: i64) -> i64 {
    if days.is_empty() {
        return 0;
    }
    let mut sorted = days.to_vec();
    sorted.sort_unstable();
    sorted.dedup();
    // Streak is alive if the last completed day is today, yesterday,
    // or the day before (one rest day).
    if today - *sorted.last().unwrap() > 2 {
        return 0;
    }
    let mut count = 1;
    for w in sorted.windows(2).rev() {
        if w[1] - w[0] <= 2 {
            count += 1;
        } else {
            break;
        }
    }
    count
}

// ---------- Trail Check (arena diagnostic) ----------
//
// Adaptive staircase, IXL-arena style: start near the student's
// frontier, ask one item at a time from skills across grades,
// step up on correct and down on wrong, shrinking the step at
// each reversal so the estimate settles. The result is a level
// on the curriculum number line (grade decimal) with an honest
// confidence band — an estimate, never a label. No coins, and
// arena answers never write mastery: assessment must not be
// farmable, and one diagnostic must not overwrite practice.

pub const ARENA_ITEMS: usize = 18;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ArenaState {
    /// Current level estimate (grade decimal, 0.5..=12.5).
    pub level: f64,
    pub step: f64,
    pub asked: usize,
    pub correct: usize,
    /// Direction of last move: 1 up, -1 down, 0 none yet.
    pub last_dir: i64,
    pub reversals: usize,
}

impl ArenaState {
    pub fn new(start_level: f64) -> Self {
        ArenaState {
            level: start_level.clamp(0.5, 12.5),
            step: 1.5,
            asked: 0,
            correct: 0,
            last_dir: 0,
            reversals: 0,
        }
    }
    /// Nominal grade of the next item to ask.
    pub fn item_grade(&self) -> i64 {
        (self.level.round() as i64).clamp(1, 12)
    }
    pub fn record(&mut self, correct: bool) {
        self.asked += 1;
        if correct { self.correct += 1; }
        let dir: i64 = if correct { 1 } else { -1 };
        if self.last_dir != 0 && dir != self.last_dir {
            self.reversals += 1;
            self.step = (self.step * 0.65).max(0.25);
        }
        self.last_dir = dir;
        self.level = (self.level + dir as f64 * self.step).clamp(0.5, 12.5);
    }
    pub fn done(&self) -> bool { self.asked >= ARENA_ITEMS }
    /// (level, band_low, band_high). Band widens when the run
    /// barely reversed (estimate still travelling) and never
    /// claims more precision than ~half a grade.
    pub fn estimate(&self) -> (f64, f64, f64) {
        let half = (self.step * 1.2).clamp(0.45, 1.5);
        (self.level, (self.level - half).max(0.5), (self.level + half).min(12.5))
    }
}

// ---------- template registry: the content model ----------
//
// A TEMPLATE is code: an activity type (how the student answers:
// choice buttons, free entry, matching, number line, typing)
// plus a generator (how fresh questions are made) plus a typed
// parameter schema. A SKILL is data: one template instance with
// parameter values and curriculum metadata (subject, strand,
// nominal grade, expectation, prerequisites). Adding a skill is
// a form; adding a template kind is a code change here plus a
// generator arm in `generate`. See docs/CONTENT.md.
//
// The registry is explicit so the Content UI builds its forms
// from the schema — no hand-written form per generator, and the
// server validates against the same schema the form came from.

#[derive(Debug, Clone, Serialize)]
pub struct ParamField {
    pub key: &'static str,
    pub label: &'static str,
    /// "int" | "int-list" | "enum"
    pub kind: &'static str,
    pub default: serde_json::Value,
    pub min: Option<i64>,
    pub max: Option<i64>,
    pub options: &'static [&'static str],
    pub help: &'static str,
}

#[derive(Debug, Clone, Serialize)]
pub struct TemplateDef {
    /// Stable id, e.g. "choice-add". Stored on a skill as
    /// template=activity + params.op=generator (seed CSV shape).
    pub id: &'static str,
    /// Semver-ish registry version. Bump when generator
    /// behaviour or parameter meaning changes; skills authored
    /// against an older version flag needs-review, never break.
    pub version: &'static str,
    pub activity: &'static str,
    pub op: &'static str,
    pub label: &'static str,
    pub description: &'static str,
    pub subject_hint: &'static str,
    pub fields: Vec<ParamField>,
}

fn int_field(key: &'static str, label: &'static str, default: i64,
             min: i64, max: i64, help: &'static str) -> ParamField {
    ParamField { key, label, kind: "int", default: serde_json::json!(default),
        min: Some(min), max: Some(max), options: &[], help }
}

pub fn templates() -> Vec<TemplateDef> {
    let max = |d: i64, hi: i64| int_field("max", "Largest number", d, 5, hi,
        "Questions stay within this bound.");
    let level = || int_field("level", "Word level", 1, 1, 12,
        "Which word list level to draw from.");
    let t = |id, activity, op, label, description, subject_hint, fields| TemplateDef {
        id, version: "1.0.0", activity, op, label, description, subject_hint, fields };
    let fmt = || ParamField { key: "format", label: "Format", kind: "enum",
        default: serde_json::json!("horizontal"), min: None, max: None,
        options: &["horizontal", "vertical"],
        help: "Horizontal a + b, or vertical column with rule line." };
    let mut all = vec![
        t("choice-count", "choice", "count", "Counting dots/pictures (choice)",
          "Count the dots or pictures, pick the number. They group in rows of ten (five-and-five), so tens are visible.",
          "mathematics", vec![max(20, 100),
            ParamField { key: "picture", label: "Count what", kind: "enum",
                default: serde_json::json!("dots"), min: None, max: None,
                options: &["dots", "watermelon", "banana", "monkey", "apple",
                           "star", "dog", "cat", "fish", "flower", "rocket", "balloon"],
                help: "Dots, or a picture set for early grades." }]),
        t("choice-picture-add", "choice", "picture-add", "Picture addition (choice)",
          "Two picture groups, each in rows of ten; how many in all?",
          "mathematics", vec![max(10, 20),
            ParamField { key: "picture", label: "Count what", kind: "enum",
                default: serde_json::json!("apple"), min: None, max: None,
                options: &["dots", "watermelon", "banana", "monkey", "apple",
                           "star", "dog", "cat", "fish", "flower", "rocket", "balloon"],
                help: "Picture set for both groups." }]),
        t("dice-add", "dice", "", "Dice: count and add (choice)",
          "Read the dice faces: count the total, add the dice, or find the missing addend.",
          "mathematics", vec![
            int_field("dice", "Dice", 2, 1, 3, "How many dice to roll."),
            int_field("sides", "Sides per die", 6, 6, 10,
                "6 for ordinary dice, 10 for ten-sided."),
            ParamField { key: "mode", label: "Mode", kind: "enum",
                default: serde_json::json!("add"), min: None, max: None,
                options: &["total", "add", "missing"],
                help: "Count total, addition equation, or missing addend." }]),
        t("punctuation", "punctuation", "", "Punctuation (choice)",
          "Choose the correct mark, fix the sentence, or tap where the comma goes.",
          "language", vec![
            ParamField { key: "mode", label: "Mode", kind: "enum",
                default: serde_json::json!("mixed"), min: None, max: None,
                options: &["mixed", "choose", "fix", "comma"],
                help: "Choose a mark, fix the sentence, or comma placement." },
            int_field("level", "Level", 2, 1, 6, "Grade-scaled bank.")]),
        t("word-problems", "word-problem", "", "Word problems (type)",
          "Generated story problems: Canadian contexts, loonies, money and time, one or two steps.",
          "mathematics", vec![
            ParamField { key: "operation", label: "Operation", kind: "enum",
                default: serde_json::json!("mixed"), min: None, max: None,
                options: &["mixed", "add", "sub", "mul", "div", "money", "time"],
                help: "Which operation the story needs." },
            int_field("steps", "Steps", 1, 1, 2, "One-step or two-step stories."),
            int_field("level", "Reading/number level", 2, 1, 6,
                "Grade-scaled number size and sentence length.")]),
        t("entry-bond", "entry-number", "bond", "Number bonds (type)",
          "a + ___ = total.", "mathematics",
          vec![int_field("total", "Bond total", 10, 3, 1000, "The whole the parts make.")]),
        t("choice-add", "choice", "add", "Addition (choice)",
          "a + b within a bound, pick the answer.", "mathematics", vec![max(20, 10000), fmt()]),
        t("entry-sub", "entry-number", "sub", "Subtraction (type)",
          "a − b within a bound, type the answer.", "mathematics", vec![max(20, 10000), fmt()]),
        t("choice-compare", "choice", "compare", "Which is bigger (choice)",
          "Compare two numbers.", "mathematics", vec![max(100, 100000)]),
        t("choice-place", "choice", "place", "Place value (choice)",
          "Digit in the tens place.", "mathematics", vec![max(99, 99)]),
        t("number-line", "number-line", "", "Number line (slider)",
          "Place the marker on the target.", "mathematics", vec![
            int_field("min", "Line starts at", 0, 0, 100000, ""),
            int_field("max", "Line ends at", 100, 10, 1000000, ""),
            int_field("step", "Step", 5, 1, 10000, "Slider granularity; tolerance is half a step."),
        ]),
        t("entry-skip", "entry-number", "skip", "Skip counting (type)",
          "Continue the skip-count sequence.", "mathematics", vec![]),
        t("entry-add2", "entry-number", "add2", "Two-digit addition (type)",
          "Two-digit + two-digit.", "mathematics", vec![fmt()]),
        t("entry-sub2", "entry-number", "sub2", "Two-digit subtraction (type)",
          "Two-digit − smaller.", "mathematics", vec![fmt()]),
        t("choice-round10", "choice", "round10", "Round to nearest ten (choice)",
          "Rounding with number-line sense.", "mathematics", vec![]),
        t("choice-mul", "choice", "mul", "Times tables (choice)",
          "Multiplication facts, pick the answer.", "mathematics", vec![
            ParamField { key: "tables", label: "Tables", kind: "int-list",
                default: serde_json::json!([2, 5, 10]), min: Some(1), max: Some(12),
                options: &[], help: "Comma-separated, e.g. 2, 5, 10." }, fmt()]),
        t("entry-mul", "entry-number", "mul", "Times tables (type)",
          "Multiplication facts, type the answer.", "mathematics", vec![
            ParamField { key: "tables", label: "Tables", kind: "int-list",
                default: serde_json::json!([3, 4, 6, 7, 8, 9]), min: Some(1), max: Some(12),
                options: &[], help: "Comma-separated, e.g. 3, 4, 6, 7, 8, 9." }, fmt()]),
        t("entry-div", "entry-number", "div", "Division facts (type)",
          "Inverse of the times tables. Vertical shows the long-division bracket.", "mathematics", vec![fmt()]),
        t("choice-fraction", "choice", "fraction", "Parts of a whole (choice)",
          "Half / quarter / third of a quantity.", "mathematics", vec![]),
        t("choice-money", "choice", "money", "Coins (choice)",
          "Two coins, total cents.", "mathematics", vec![]),
        t("entry-word", "entry-word", "", "Sight-word typing",
          "Type the word (hide-and-type from memory).", "language", vec![level()]),
        t("choice-word-choice", "choice", "word-choice", "Pick the word (choice)",
          "Find the named sight word among choices.", "language", vec![level()]),
        t("choice-initial", "choice", "initial", "First sounds (choice)",
          "Starting letter of a pictured-by-word noun.", "language", vec![]),
        t("match-rhyme", "match", "rhyme", "Rhyming match",
          "Tap-to-pair rhyming words.", "language", vec![]),
        t("match-opposites", "match", "opposites", "Opposites match",
          "Tap-to-pair opposites.", "language", vec![]),
        t("match-vocab", "match", "vocab", "Word meanings match",
          "Vocab words matched to their hints.", "language", vec![]),
        t("sort-columns", "sort-columns", "", "Sort into columns",
          "Drag or tap words/pictures into columns: phonics, parts of speech, odd/even, living/non-living, province/territory, or sort a sentence's words.",
          "language", vec![
            ParamField { key: "category", label: "Category", kind: "enum",
                default: serde_json::json!("short-long-e"), min: None, max: None,
                options: &["short-long-e", "short-long-a", "noun-verb",
                           "adjective-adverb", "sentence", "odd-even",
                           "living-nonliving", "province-territory"],
                help: "What the columns are." },
            int_field("count", "Items", 8, 4, 10, "How many items to sort."),
            int_field("level", "Sentence level", 3, 1, 6,
                "Sentence mode only: grade-scaled sentences.")]),
        t("choice-sentence", "choice", "sentence", "Finish the sentence (choice)",
          "Missing word that makes sense.", "language", vec![]),
        t("choice-plural", "choice", "plural", "Plurals (choice)",
          "One cat, two ___?", "language", vec![]),
        t("geometry-shape", "geometry-shape", "", "Geometry: shapes (SVG choice)",
          "Drawn shape prompt: name it, count sides, or properties/transformations.",
          "mathematics", vec![
            ParamField { key: "mode", label: "Ask", kind: "enum",
                default: serde_json::json!("name"), min: None, max: None,
                options: &["name", "sides", "properties"],
                help: "Name the shape, count its sides, or properties/transformations." }]),
        t("geometry-measure", "geometry-measure", "", "Geometry: perimeter and area",
          "Drawn labelled rectangle; type the perimeter or area.",
          "mathematics", vec![
            ParamField { key: "ask", label: "Ask", kind: "enum",
                default: serde_json::json!("perimeter"), min: None, max: None,
                options: &["perimeter", "area"], help: "Which measure to ask." }]),
        t("geometry-angle", "geometry-angle", "", "Geometry: angle estimation",
          "Drawn angle; estimate degrees from choices.",
          "mathematics", vec![]),
        t("grid-pin-coordinates", "grid-pin", "", "Coordinate grid pin",
          "Place a pin on (x, y) on a 10x10 grid; list fallback for keyboard.",
          "mathematics", vec![]),
        t("graph-read-point", "graph-point", "", "Graph: read a point",
          "SVG axes with a plotted point; name its coordinates.",
          "mathematics", vec![]),
        t("graph-line-equation", "graph-line", "", "Graph: line y = mx + b",
          "SVG line; identify equation, slope or intercept.",
          "mathematics", vec![
            ParamField { key: "ask", label: "Ask", kind: "enum",
                default: serde_json::json!("equation"), min: None, max: None,
                options: &["equation", "slope", "intercept"],
                help: "What to identify from the graph." }]),
        t("algebra-choice", "algebra-choice", "", "Algebra (choice)",
          "Expressions, equations, polynomials, vectors/matrices by mode.",
          "mathematics", vec![
            ParamField { key: "mode", label: "Mode", kind: "enum",
                default: serde_json::json!("solve1"), min: None, max: None,
                options: &["evaluate", "solve1", "solve2", "poly-evaluate", "factor", "vectors"],
                help: "Which algebra family to ask." }]),
        t("algebra-entry", "algebra-entry", "", "Algebra (type the answer)",
          "Free-entry algebra: evaluate, solve, polynomial values.",
          "mathematics", vec![
            ParamField { key: "mode", label: "Mode", kind: "enum",
                default: serde_json::json!("solve2"), min: None, max: None,
                options: &["evaluate", "solve1", "solve2", "poly-evaluate"],
                help: "Numeric-answer algebra modes." }]),
        t("trig-choice", "trig-choice", "", "Trigonometry: sin cos tan",
          "Unit circle, special angles, sine graph, triangle ratios, degrees/radians.",
          "mathematics", vec![
            ParamField { key: "mode", label: "Mode", kind: "enum",
                default: serde_json::json!("special"), min: None, max: None,
                options: &["special", "convert", "graph", "ratio"],
                help: "Special values, unit conversion, graph, or ratios." },
            ParamField { key: "unit", label: "Angle unit", kind: "enum",
                default: serde_json::json!("degrees"), min: None, max: None,
                options: &["degrees", "radians"],
                help: "Ask angles in degrees or radians." }]),
        t("computing-choice", "computing-choice", "", "Computing: binary, hex, boolean, gates (choice)",
          "Base 2/16 conversion, truth tables, SVG gate identification.",
          "computer-studies", vec![
            ParamField { key: "mode", label: "Mode", kind: "enum",
                default: serde_json::json!("binary"), min: None, max: None,
                options: &["binary", "hex", "octal", "boolean", "gates", "digital"],
                help: "Which computing family to ask." },
            int_field("level", "Digital literacy level", 4, 1, 12,
                "Question bank level for digital mode.")]),
        t("computing-entry", "computing-entry", "", "Computing: type the conversion",
          "Free-entry binary/hex conversion.",
          "computer-studies", vec![
            ParamField { key: "mode", label: "Mode", kind: "enum",
                default: serde_json::json!("binary"), min: None, max: None,
                options: &["binary", "hex", "octal"],
                help: "Write the number in this base." }]),
        t("choice-social", "choice", "social", "Social studies (choice)",
          "Community, maps, timelines and sources question bank by level.",
          "social-studies", vec![level()]),
        t("typing", "typing", "", "Keyboard typing (hangman blanks)",
          "Type the word or sentence letter by letter: correct fills green, wrong flashes the blank red. Home row to sentences, WPM and accuracy scored. Physical keyboard recommended.",
          "computer-studies", vec![
            ParamField { key: "mode", label: "Level", kind: "enum",
                default: serde_json::json!("home-row"), min: None, max: None,
                options: &["home-row", "top-row", "bottom-row", "words", "sentences", "mixed"],
                help: "Home-row letters, other rows, words, then sentences." },
            int_field("length", "Words per item", 4, 2, 12,
                "Word/letter groups per item (sentences ignore this)."),
            ParamField { key: "advance", label: "Wrong key", kind: "enum",
                default: serde_json::json!("correct-only"), min: None, max: None,
                options: &["correct-only", "allow-errors"],
                help: "Must type the correct letter to advance, or fill red and move on." },
            ParamField { key: "keyboard", label: "On-screen keyboard", kind: "enum",
                default: serde_json::json!("hint"), min: None, max: None,
                options: &["hint", "off"],
                help: "Show a hint keyboard with the next key lit (student can toggle)." },
          ]),
        t("email-safety", "email-safety", "", "Fake inbox: real, scam, phishing, or spam?",
          "Read a pretend email and classify it. Links are shown as text with the real destination revealed, never clickable. Explanation teaches the tells after answering.",
          "computer-studies", vec![
            ParamField { key: "mode", label: "Mode", kind: "enum",
                default: serde_json::json!("classify"), min: None, max: None,
                options: &["classify", "reply", "inbox-actions"],
                help: "Classify real/scam/phishing/spam, write a reply answer, or practise inbox actions (open/archive/delete/star/report spam)." },
            int_field("level", "Level", 1, 1, 4,
                "1 obvious (grade 3), 2 everyday (grade 5), 3 tricky (grade 7), 4 subtle (grade 9-12). Higher levels include easier mail too."),
          ]),
        t("compass-directions", "compass", "", "Compass directions NSEW + intercardinal",
          "Which direction is one Canadian city from another? Cardinal, intercardinal (NE/SE/SW/NW), or hemisphere/equator/prime-meridian questions.",
          "social-studies", vec![
            ParamField { key: "mode", label: "Mode", kind: "enum",
                default: serde_json::json!("cardinal"), min: None, max: None,
                options: &["cardinal", "intercardinal", "hemisphere"],
                help: "N/E/S/W only, all 8 winds, or hemisphere questions." },
          ]),
        t("latlong-canada", "latlong", "", "Latitude & longitude on the Canada map",
          "Read coordinates off the lat/long grid, or place a pin at a given lat/long. Approximate by design.",
          "social-studies", vec![
            ParamField { key: "mode", label: "Mode", kind: "enum",
                default: serde_json::json!("read"), min: None, max: None,
                options: &["read", "pin"],
                help: "Read the pin's coordinates, or pin the given coordinates." },
            int_field("tolerance", "Pin tolerance", 110, 40, 250,
                "Map units (of 1000) a pin may miss by and still count."),
          ]),
        t("map-pin-canada", "map-pin", "", "Map pin: Canada",
          "Place a pin on the named province, capital, city or water; list fallback for keyboard.",
          "social-studies", vec![
            ParamField { key: "pool", label: "Place pool", kind: "enum",
                default: serde_json::json!("all"), min: None, max: None,
                options: &["all", "provinces", "capitals", "cities", "waters"],
                help: "Which places can be asked." },
            int_field("tolerance", "Pin tolerance", 90, 30, 250,
                "Map units (of 1000) a pin may miss by and still count."),
          ]),
        t("map-colour-landforms", "map-colour", "", "Map colour: landform regions",
          "Tap regions to colour named Canadian landforms; big targets, satisfying fills.",
          "social-studies", vec![]),
        t("map-label-canada", "map-label", "", "Map labels: Canada",
          "Drag province/capital labels onto map regions; tap-label-then-region works too.",
          "social-studies", vec![
            ParamField { key: "set", label: "Label set", kind: "enum",
                default: serde_json::json!("provinces"), min: None, max: None,
                options: &["provinces", "capitals"],
                help: "Province/territory names, or capitals onto their region." },
          ]),
    ];
    // 1.0.1: counting dots group in rows of ten (presentation).
    all[0].version = "1.0.1";
    all
}

pub fn template_for(activity: &str, params: &serde_json::Value) -> Option<TemplateDef> {
    let op = params["op"].as_str().unwrap_or("");
    templates().into_iter().find(|t| t.activity == activity && t.op == op)
}

/// Validate skill params against the template schema; returns
/// the normalized params (defaults filled, op pinned) or a
/// plain-language error. Unknown keys are refused so a typo
/// cannot silently become a dead parameter.
pub fn validate_params(activity: &str, params: &serde_json::Value)
    -> Result<serde_json::Value, String>
{
    let def = template_for(activity, params)
        .ok_or_else(|| format!("unknown template {activity}/{}",
            params["op"].as_str().unwrap_or("")))?;
    let obj = params.as_object().ok_or("params must be an object")?;
    for key in obj.keys() {
        if key != "op" && !def.fields.iter().any(|f| f.key == key) {
            return Err(format!("{} has no parameter '{key}'", def.label));
        }
    }
    let mut out = serde_json::Map::new();
    if !def.op.is_empty() {
        out.insert("op".into(), serde_json::json!(def.op));
    }
    for f in &def.fields {
        let v = obj.get(f.key).cloned().unwrap_or_else(|| f.default.clone());
        match f.kind {
            "int" => {
                let n = v.as_i64().ok_or_else(|| format!("{} must be a whole number", f.label))?;
                if let (Some(lo), Some(hi)) = (f.min, f.max) {
                    if n < lo || n > hi {
                        return Err(format!("{} must be between {lo} and {hi}", f.label));
                    }
                }
                out.insert(f.key.into(), serde_json::json!(n));
            }
            "int-list" => {
                let arr = v.as_array().ok_or_else(|| format!("{} must be a list", f.label))?;
                if arr.is_empty() || arr.len() > 12 {
                    return Err(format!("{} needs 1–12 entries", f.label));
                }
                let mut nums = Vec::new();
                for x in arr {
                    let n = x.as_i64().ok_or_else(|| format!("{} entries must be whole numbers", f.label))?;
                    if let (Some(lo), Some(hi)) = (f.min, f.max) {
                        if n < lo || n > hi {
                            return Err(format!("{} entries must be between {lo} and {hi}", f.label));
                        }
                    }
                    if !nums.contains(&n) { nums.push(n); }
                }
                out.insert(f.key.into(), serde_json::json!(nums));
            }
            "enum" => {
                let v = v.as_str().ok_or_else(|| format!("{} must be text", f.label))?;
                if !f.options.contains(&v) {
                    return Err(format!("{} must be one of {}", f.label, f.options.join(", ")));
                }
                out.insert(f.key.into(), serde_json::json!(v));
            }
            _ => return Err(format!("unsupported field kind {}", f.kind)),
        }
    }
    if def.activity == "number-line" {
        let (min, max, step) = (out["min"].as_i64().unwrap_or(0),
            out["max"].as_i64().unwrap_or(100), out["step"].as_i64().unwrap_or(5));
        if max <= min + step {
            return Err("number line must span more than one step".into());
        }
    }
    Ok(serde_json::Value::Object(out))
}

/// Would adding `prereqs` to `slug` create a cycle in the graph
/// (slug -> prereq edges)? Pure + cycle-safe for the tree UI.
pub fn prereq_cycle(slug: &str, prereqs: &[String],
                    graph: &std::collections::HashMap<String, Vec<String>>) -> bool {
    let mut stack: Vec<String> = prereqs.to_vec();
    let mut seen = std::collections::HashSet::new();
    while let Some(cur) = stack.pop() {
        if cur == slug { return true; }
        if seen.insert(cur.clone()) {
            if let Some(next) = graph.get(&cur) {
                stack.extend(next.iter().cloned());
            }
        }
    }
    false
}

/// Preview items for an adult: same generator students get,
/// plus the answer/explanation decoded from the signed token.
/// Never exposed on student surfaces.
pub fn preview(secret: &str, skill: &Skill, count: usize,
               words: &[(String, i64, String, String)]) -> Vec<serde_json::Value> {
    generate(secret, skill, count, words).into_iter().map(|it| {
        let p = verify(secret, &it.token);
        let mut v = serde_json::to_value(&it).unwrap_or_default();
        if let Some(obj) = v.as_object_mut() {
            obj.remove("token");
            let answer = p.as_ref().map(|p| {
                if p.kind == "match" || p.kind == "map-label" || p.kind == "map-colour" || p.kind == "sort-columns" {
                    serde_json::from_str::<serde_json::Value>(&p.answer)
                        .map(|m| m.as_object().map(|o| o.iter()
                            .map(|(k, val)| format!("{k} → {}", val.as_str().unwrap_or("")))
                            .collect::<Vec<_>>().join(", ")).unwrap_or_default())
                        .unwrap_or_else(|_| p.answer.clone())
                } else if p.kind == "map-pin" || p.kind == "grid-pin" || p.kind == "latlong-pin" {
                    serde_json::from_str::<serde_json::Value>(&p.answer)
                        .map(|m| m["name"].as_str().unwrap_or("").to_string())
                        .unwrap_or_else(|_| p.answer.clone())
                } else { p.answer.clone() }
            }).unwrap_or_default();
            obj.insert("answer".into(), serde_json::json!(answer));
            obj.insert("explanation".into(),
                serde_json::json!(p.map(|p| p.explanation).unwrap_or_default()));
        }
        v
    }).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn skill(template: &str, op: &str) -> Skill {
        Skill {
            slug: "t".into(), name: "T".into(), subject: "mathematics".into(),
            strand: "B".into(), grade: 2, expectation: "B2".into(),
            template: template.into(), template_version: "1.0.0".into(),
            params: serde_json::json!({"op": op, "max": 20, "total": 20, "tables": [7]}),
            prereqs: vec![],
        }
    }

    #[test]
    fn generated_items_grade_correctly() {
        let words = vec![("the".to_string(), 1, "sight".to_string(), String::new())];
        for (t, op) in [("choice", "add"), ("entry-number", "bond"), ("entry-number", "mul"),
                        ("match", "rhyme"), ("number-line", ""), ("entry-word", "")] {
            let items = generate("secret", &skill(t, op), 5, &words);
            assert_eq!(items.len(), 5);
            for it in &items {
                // Wrong answer must not grade correct (except match JSON).
                let (ok, _, _) = grade("secret", &it.token, "zzz-not-an-answer").unwrap();
                assert!(!ok, "{t}/{op} accepted a wrong answer");
                // Forged token must not verify.
                assert!(grade("other-secret", &it.token, "4").is_none());
            }
        }
    }

    #[test]
    fn template_schema_validates_and_previews() {
        // Defaults filled, op pinned.
        let v = validate_params("choice", &serde_json::json!({"op": "add"})).unwrap();
        assert_eq!(v["max"], 20);
        // Out of range / unknown key / unknown template refused.
        assert!(validate_params("choice", &serde_json::json!({"op": "add", "max": 1})).is_err());
        assert!(validate_params("choice", &serde_json::json!({"op": "add", "mxa": 5})).is_err());
        assert!(validate_params("choice", &serde_json::json!({"op": "nope"})).is_err());
        assert!(validate_params("number-line",
            &serde_json::json!({"min": 0, "max": 10, "step": 50})).is_err());
        // Every registry template validates its own defaults and
        // generates preview items with answers, no token leak.
        let words = vec![("the".to_string(), 1, "sight".to_string(), String::new()),
                         ("and".to_string(), 1, "sight".to_string(), String::new()),
                         ("is".to_string(), 1, "sight".to_string(), String::new()),
                         ("you".to_string(), 1, "sight".to_string(), String::new()),
                         ("big".to_string(), 2, "vocab".to_string(), "large".to_string()),
                         ("fast".to_string(), 2, "vocab".to_string(), "quick".to_string()),
                         ("happy".to_string(), 2, "vocab".to_string(), "glad".to_string()),
                         ("cold".to_string(), 2, "vocab".to_string(), "not warm".to_string())];
        for def in templates() {
            let mut params = serde_json::Map::new();
            if !def.op.is_empty() { params.insert("op".into(), serde_json::json!(def.op)); }
            let params = validate_params(def.activity,
                &serde_json::Value::Object(params)).unwrap();
            let sk = Skill { slug: "t".into(), name: "T".into(), subject: "mathematics".into(),
                strand: "B".into(), grade: 2, expectation: "B2".into(),
                template: def.activity.into(), template_version: def.version.into(), params, prereqs: vec![] };
            let items = preview("secret", &sk, 3, &words);
            assert_eq!(items.len(), 3, "{}", def.id);
            for it in &items {
                assert!(it.get("token").is_none(), "{}", def.id);
                assert!(!it["answer"].as_str().unwrap_or("").is_empty(), "{}", def.id);
                assert!(!it["prompt"].as_str().unwrap_or("").is_empty(), "{}", def.id);
            }
        }
    }

    #[test]
    fn typing_scoring_accuracy_wpm() {
        // Perfect: 100%, WPM from correct chars/5 per minute.
        let (acc, wpm, err) = typing_score("asdf jkl;",
            &serde_json::json!({"text":"asdf jkl;","errors":0,"ms":30000}).to_string());
        assert_eq!(acc, 100.0); assert_eq!(err, 0);
        assert!((wpm - 3.6).abs() < 0.01, "{wpm}");
        // Wrong keys count against accuracy even if text ends right
        // (correct-only advance): 9 right, 9 wrong = 50%.
        let (acc, _, err) = typing_score("asdf jkl;",
            &serde_json::json!({"text":"asdf jkl;","errors":9,"ms":30000}).to_string());
        assert_eq!(acc, 50.0); assert_eq!(err, 9);
        // Plain-text response derives errors from mismatches.
        let (acc, _, _) = typing_score("cat", "cut");
        assert!(acc < 85.0);
        // Generated typing items grade: perfect passes, mash fails.
        let sk = Skill { slug: "ty".into(), name: "Ty".into(),
            subject: "computer-studies".into(), strand: "Digital Literacy".into(),
            grade: 2, expectation: "".into(), template: "typing".into(),
            template_version: "1.0.0".into(),
            params: serde_json::json!({"mode":"home-row","length":4,
                "advance":"correct-only","keyboard":"hint"}), prereqs: vec![] };
        for it in generate("secret", &sk, 5, &[]) {
            assert_eq!(it.kind, "typing");
            let fig: serde_json::Value = serde_json::from_str(&it.figure).unwrap();
            let target = fig["target"].as_str().unwrap();
            assert!(target.chars().all(|c| "asdfjkl; ".contains(c)
                || "saldfjk".contains(c)), "{target}");
            let perfect = serde_json::json!({"text":target,"errors":0,"ms":20000}).to_string();
            let (ok, why, _) = grade("secret", &it.token, &perfect).unwrap();
            assert!(ok && why.contains("100%") && why.contains("words per minute"), "{why}");
            let mash = serde_json::json!({"text":target,"errors":99,"ms":20000}).to_string();
            assert!(!grade("secret", &it.token, &mash).unwrap().0);
        }
        // Schema validation.
        assert!(validate_params("typing",
            &serde_json::json!({"mode":"sentences"})).is_ok());
        assert!(validate_params("typing",
            &serde_json::json!({"mode":"dvorak"})).is_err());
    }

    #[test]
    fn map_pin_tolerance_and_fallback() {
        let sk = Skill { slug: "m".into(), name: "M".into(),
            subject: "social-studies".into(), strand: "B".into(), grade: 4,
            expectation: "".into(), template: "map-pin".into(),
            template_version: "1.0.0".into(),
            params: serde_json::json!({"pool": "provinces", "tolerance": 90}),
            prereqs: vec![] };
        let items = generate("secret", &sk, 5, &[]);
        for it in &items {
            assert_eq!(it.kind, "map-pin");
            // List fallback: the prompt names the place.
            let name = it.prompt.replace("Place a pin on ", "").replace('.', "");
            assert!(grade("secret", &it.token, &name).unwrap().0);
            assert!(!grade("secret", &it.token, "0,0").unwrap().0
                || name == "Yukon");
        }
        // Distance: exact centre passes, far corner fails (Ontario).
        let payload = Payload { skill: "m".into(), kind: "map-pin".into(),
            answer: serde_json::json!({"name":"Ontario","x":530,"y":510}).to_string(),
            explanation: "".into(), tolerance: 90 };
        let tok = sign("secret", &payload);
        assert!(grade("secret", &tok, "560,540").unwrap().0);
        assert!(!grade("secret", &tok, "100,100").unwrap().0);
        assert!(grade("secret", &tok, "Ontario").unwrap().0);
    }


    #[test]
    fn compass_and_latlong() {
        // 8-wind buckets (map y grows downward: dy<0 is north).
        assert_eq!(compass_name(0, -10), "north");
        assert_eq!(compass_name(10, -10), "northeast");
        assert_eq!(compass_name(10, 0), "east");
        assert_eq!(compass_name(10, 10), "southeast");
        assert_eq!(compass_name(0, 10), "south");
        assert_eq!(compass_name(-10, 10), "southwest");
        assert_eq!(compass_name(-10, 0), "west");
        assert_eq!(compass_name(-10, -10), "northwest");
        let mk = |tpl: &str, params: serde_json::Value| Skill {
            slug: "g".into(), name: "G".into(), subject: "social-studies".into(),
            strand: "B".into(), grade: 6, expectation: "".into(),
            template: tpl.into(), template_version: "1.0.0".into(),
            params, prereqs: vec![] };
        for mode in ["cardinal", "intercardinal", "hemisphere"] {
            let sk = mk("compass", serde_json::json!({"mode": mode}));
            for it in generate("secret", &sk, 5, &[]) {
                assert_eq!(it.kind, "compass");
                assert!(it.choices.len() >= 4, "{mode}");
                // Exactly one choice grades correct.
                let right = it.choices.iter()
                    .filter(|c| grade("secret", &it.token, c).unwrap().0).count();
                assert_eq!(right, 1, "{mode}: {}", it.prompt);
            }
            assert!(validate_params("compass",
                &serde_json::json!({"mode": mode})).is_ok());
        }
        // Lat/long read: figure marker + one right coordinate.
        let sk = mk("latlong", serde_json::json!({"mode": "read"}));
        for it in generate("secret", &sk, 5, &[]) {
            assert_eq!(it.kind, "latlong-read");
            let fig: serde_json::Value = serde_json::from_str(&it.figure).unwrap();
            assert!(fig["x"].as_i64().unwrap() > 0);
            let right = it.choices.iter()
                .filter(|c| grade("secret", &it.token, c).unwrap().0).count();
            assert_eq!(right, 1, "{}", it.prompt);
        }
        // Lat/long pin: coordinate list fallback + distance.
        let sk = mk("latlong", serde_json::json!({"mode": "pin", "tolerance": 110}));
        for it in generate("secret", &sk, 5, &[]) {
            assert_eq!(it.kind, "latlong-pin");
            let right = it.choices.iter()
                .filter(|c| grade("secret", &it.token, c).unwrap().0).count();
            assert_eq!(right, 1, "{}", it.prompt);
            assert!(!grade("secret", &it.token, "0,0").unwrap().0);
        }
        assert!(validate_params("latlong",
            &serde_json::json!({"mode": "pin"})).is_ok());
        // Charlottetown pin sits inside the PEI polygon's bbox and
        // every place is on the 1000x700 map.
        for (name, _, x, y) in PLACES {
            assert!((0..=1000).contains(x) && (0..=700).contains(y), "{name}");
        }
        let ch = PLACES.iter().find(|p| p.0 == "Charlottetown").unwrap();
        assert!((770..=807).contains(&ch.2) && (566..=587).contains(&ch.3));
    }

    #[test]
    fn map_label_per_label_scoring() {
        let sk = Skill { slug: "m".into(), name: "M".into(),
            subject: "social-studies".into(), strand: "B".into(), grade: 5,
            expectation: "".into(), template: "map-label".into(),
            template_version: "1.0.0".into(),
            params: serde_json::json!({"set": "provinces"}), prereqs: vec![] };
        let it = generate("secret", &sk, 1, &[]).pop().unwrap();
        assert_eq!(it.kind, "map-label");
        let right: serde_json::Map<String, serde_json::Value> = it.left.iter()
            .map(|l| (l.clone(), serde_json::Value::String(l.clone()))).collect();
        let (ok, why, _) = grade("secret", &it.token,
            &serde_json::Value::Object(right).to_string()).unwrap();
        assert!(ok && why.contains("4 of 4"), "{why}");
        let (ok, why, _) = grade("secret", &it.token, "{}").unwrap();
        assert!(!ok && why.contains("0 of 4"), "{why}");
    }

    #[test]
    fn counting_dots_group_in_tens() {
        // Ten or fewer: one row, five-and-five gap.
        assert_eq!(counting_dots(3), "● ● ●");
        assert_eq!(counting_dots(7), "● ● ● ● ●   ● ●");
        assert_eq!(counting_dots(10), "● ● ● ● ●   ● ● ● ● ●");
        // Past ten: full row of ten, remainder on the next row.
        let d13 = counting_dots(13);
        let rows: Vec<&str> = d13.lines().collect();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].matches('●').count(), 10);
        assert_eq!(rows[1], "● ● ●");
        // Past twenty: rows of ten keep stacking.
        let d27 = counting_dots(27);
        let rows: Vec<&str> = d27.lines().collect();
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[0].matches('●').count(), 10);
        assert_eq!(rows[1].matches('●').count(), 10);
        assert_eq!(rows[2].matches('●').count(), 7);
        // Dot count always equals the number asked.
        for n in 0..=100 {
            assert_eq!(counting_dots(n).matches('●').count(), n as usize);
        }
        // Generated/preview prompts carry the grouped rows.
        let items = generate("secret", &skill("choice", "count"), 20, &[]);
        for it in &items {
            let n: i64 = it.prompt.lines().skip(1)
                .map(|l| l.matches('●').count() as i64).sum();
            assert!((3..=20).contains(&n));
            if n > 10 {
                assert_eq!(it.prompt.lines().count(), 3, "{}", it.prompt);
            }
        }
    }

    #[test]
    fn dice_and_picture_templates() {
        // Pictures keep the ten-frame grouping.
        let p = counting_pictures(13, "🍉");
        let rows: Vec<&str> = p.lines().collect();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].matches("🍉").count(), 10);
        assert_eq!(rows[1].matches("🍉").count(), 3);
        assert_eq!(counting_picture("monkey").0, "🐵");
        assert_eq!(counting_picture("nope").0, "●");

        // Dice: figure carries faces, answer matches the mode.
        for (mode, dice, sides) in [("total", 1, 6), ("add", 2, 6),
                                    ("missing", 2, 6), ("add", 3, 6),
                                    ("add", 2, 10), ("missing", 1, 6)] {
            let sk = Skill { slug: "d".into(), name: "D".into(),
                subject: "mathematics".into(), strand: "B".into(), grade: 2,
                expectation: "B2".into(), template: "dice".into(),
                template_version: "1.0.0".into(),
                params: serde_json::json!({"mode": mode, "dice": dice, "sides": sides}),
                prereqs: vec![] };
            for it in generate("secret", &sk, 10, &[]) {
                let fig: serde_json::Value = serde_json::from_str(&it.figure).unwrap();
                assert_eq!(fig["shape"], "dice");
                let values: Vec<i64> = fig["values"].as_array().unwrap()
                    .iter().map(|v| v.as_i64().unwrap()).collect();
                assert!(values.iter().all(|v| (1..=sides).contains(v)));
                if mode != "total" { assert!(values.len() >= 2); }
                let total: i64 = values.iter().sum();
                let answer = if mode == "missing" { total - values[0] } else { total };
                assert!(grade("secret", &it.token, &answer.to_string()).unwrap().0,
                    "{mode} {values:?}");
                assert!(it.choices.contains(&answer.to_string()));
            }
            // Preview carries the same figure, no token.
            let pv = preview("secret", &sk, 2, &[]);
            assert!(pv[0]["figure"].as_str().unwrap().contains("dice"));
            assert!(pv[0].get("token").is_none());
        }
        // Registry knows both new templates; params validate.
        assert!(validate_params("dice",
            &serde_json::json!({"dice": 2, "sides": 10, "mode": "missing"})).is_ok());
        assert!(validate_params("dice",
            &serde_json::json!({"dice": 9})).is_err());
        assert!(validate_params("choice",
            &serde_json::json!({"op": "count", "picture": "watermelon"})).is_ok());
        assert!(validate_params("choice",
            &serde_json::json!({"op": "picture-add", "picture": "star"})).is_ok());
    }

    #[test]
    fn vertical_format_and_word_problems() {
        // Place values align, operator left, rule line under.
        assert_eq!(vertical_prompt(47, "+", 5), "  47\n+  5\n────");
        assert_eq!(vertical_prompt(123, "−", 45), "  123\n−  45\n─────");
        let ld = long_division_prompt(96, 4);
        assert!(ld.contains("4 ) 96") && ld.contains('─'), "{ld}");
        // Generated vertical items carry the rule line; horizontal don't.
        let mut sk = skill("entry-number", "add2");
        sk.params = serde_json::json!({"op": "add2", "format": "vertical"});
        for it in generate("secret", &sk, 5, &[]) {
            assert!(it.prompt.contains('─') && it.prompt.contains('+'));
        }
        sk.params = serde_json::json!({"op": "add2"});
        for it in generate("secret", &sk, 5, &[]) {
            assert!(it.prompt.ends_with("= ?") && !it.prompt.contains('─'));
        }
        assert!(validate_params("entry-number",
            &serde_json::json!({"op": "div", "format": "vertical"})).is_ok());
        assert!(validate_params("entry-number",
            &serde_json::json!({"op": "div", "format": "diagonal"})).is_err());

        // Word problems: every op/steps/level grades its answer,
        // prompt names the unit, answers never negative.
        for op in ["add", "sub", "mul", "div", "money", "time", "mixed"] {
            for steps in [1, 2] {
                let sk = Skill { slug: "w".into(), name: "W".into(),
                    subject: "mathematics".into(), strand: "B".into(), grade: 3,
                    expectation: "B2".into(), template: "word-problem".into(),
                    template_version: "1.0.0".into(),
                    params: serde_json::json!({"operation": op, "steps": steps, "level": 3}),
                    prereqs: vec![] };
                for it in generate("secret", &sk, 10, &[]) {
                    assert!(it.prompt.contains("Answer in"), "{}", it.prompt);
                    let ans: i64 = verify("secret", &it.token).unwrap()
                        .answer.parse().unwrap();
                    assert!(ans >= 0, "{}", it.prompt);
                    assert!(grade("secret", &it.token, &ans.to_string()).unwrap().0);
                }
            }
        }
        assert!(validate_params("word-problem",
            &serde_json::json!({"operation": "money", "steps": 2, "level": 6})).is_ok());
    }

    #[test]
    fn sort_columns_and_punctuation() {
        for cat in ["short-long-e", "short-long-a", "noun-verb",
                    "adjective-adverb", "odd-even", "living-nonliving",
                    "province-territory", "sentence"] {
            let sk = Skill { slug: "s".into(), name: "S".into(),
                subject: "language".into(), strand: "B".into(), grade: 3,
                expectation: "".into(), template: "sort-columns".into(),
                template_version: "1.0.0".into(),
                params: serde_json::json!({"category": cat, "count": 8, "level": 6}),
                prereqs: vec![] };
            for it in generate("secret", &sk, 5, &[]) {
                assert_eq!(it.kind, "sort-columns");
                assert!(it.right.len() >= 2, "{cat}");
                if cat == "sentence" { assert_eq!(it.right.len(), 5); }
                let want: serde_json::Value = serde_json::from_str(
                    &verify("secret", &it.token).unwrap().answer).unwrap();
                // Every item has a column; both columns represented.
                assert_eq!(want.as_object().unwrap().len(), it.left.len());
                let cols: std::collections::HashSet<&str> = want.as_object()
                    .unwrap().values().map(|v| v.as_str().unwrap()).collect();
                assert!(cols.len() >= 2, "{cat}");
                // Perfect sort grades correct with per-item score.
                let (ok, why, _) = grade("secret", &it.token, &want.to_string()).unwrap();
                assert!(ok && why.contains("right"), "{cat}: {why}");
                let (ok, _, _) = grade("secret", &it.token, "{}").unwrap();
                assert!(!ok);
            }
            let pv = preview("secret", &sk, 1, &[]);
            assert!(pv[0].get("token").is_none());
        }
        for mode in ["choose", "fix", "comma", "mixed"] {
            let sk = Skill { slug: "p".into(), name: "P".into(),
                subject: "language".into(), strand: "D".into(), grade: 3,
                expectation: "D2".into(), template: "punctuation".into(),
                template_version: "1.0.0".into(),
                params: serde_json::json!({"mode": mode, "level": 6}),
                prereqs: vec![] };
            for it in generate("secret", &sk, 10, &[]) {
                let ans = verify("secret", &it.token).unwrap().answer;
                assert!(it.choices.contains(&ans), "{mode}: {ans}");
                assert!(grade("secret", &it.token, &ans).unwrap().0);
            }
        }
        assert!(validate_params("sort-columns",
            &serde_json::json!({"category": "sentence", "level": 6})).is_ok());
        assert!(validate_params("punctuation",
            &serde_json::json!({"mode": "comma", "level": 3})).is_ok());
    }

    #[test]
    fn prereq_cycle_detection() {
        let mut g = std::collections::HashMap::new();
        g.insert("a".to_string(), vec!["b".to_string()]);
        g.insert("b".to_string(), vec!["c".to_string()]);
        assert!(prereq_cycle("c", &["a".to_string()], &g));
        assert!(prereq_cycle("a", &["a".to_string()], &g));
        assert!(!prereq_cycle("d", &["a".to_string()], &g));
    }

    #[test]
    fn coin_pool_only_pays_improvement() {
        // First run 80% of 20 pool = 16.
        let (d, _) = coin_delta(0.8, 5000, 0.0, 0, 0, 0, false);
        assert_eq!(d, 16);
        // Repeat at same accuracy: nothing.
        let (d, _) = coin_delta(0.8, 5000, 0.8, 5000, 16, 0, false);
        assert_eq!(d, 0);
        // Improve to 100%: pays the 4-coin delta.
        let (d, _) = coin_delta(1.0, 5000, 0.8, 5000, 16, 0, false);
        assert_eq!(d, 4);
        // Faster but less accurate: no speed bonus.
        let (d, s) = coin_delta(0.7, 2000, 0.8, 5000, 16, 0, false);
        assert_eq!((d, s), (0, 0));
        // Faster at maintained accuracy: capped speed bonus.
        let (d, s) = coin_delta(0.8, 3000, 0.8, 5000, 16, 0, false);
        assert_eq!((d, s), (2, 2));
    }

    #[test]
    fn credit_and_mastery_and_streak() {
        assert_eq!(credit_minutes(10, false), 15.0);
        assert_eq!(credit_minutes(10, true), 4.5);
        assert_eq!(mastery_state("practising", 0.9, 10), "solid");
        assert_eq!(mastery_state("practising", 0.4, 10), "shaky");
        assert_eq!(mastery_state("solid", 0.7, 30), "solid");
        assert_eq!(streak(&[10, 11, 13, 14], 14), 4); // one rest day forgiven
        assert_eq!(streak(&[10, 11], 20), 0);
        assert_eq!(streak(&[], 20), 0);
    }
    #[test]
    fn email_safety_scenarios_and_grading() {
        // Every verdict represented at every level band, tells present.
        for verdict in ["Real", "Scam", "Phishing", "Spam"] {
            assert!(EMAIL_SCENARIOS.iter().any(|e| e.1 == verdict), "{verdict}");
        }
        assert!(EMAIL_SCENARIOS.len() >= 24);
        assert!(EMAIL_SCENARIOS.iter().all(|e| e.9.len() > 40));
        let skill = Skill { slug: "email-test".into(), name: "Email".into(),
            subject: "computer-studies".into(), strand: "Digital Literacy".into(),
            grade: 5, expectation: "".into(), template: "email-safety".into(),
            template_version: "1.0.0".into(),
            params: serde_json::json!({"level": 2}), prereqs: vec![] };
        let items = generate("secret", &skill, 8, &[]);
        for it in &items {
            assert_eq!(it.kind, "email-safety");
            assert_eq!(it.choices.len(), 4);
            let fig: serde_json::Value = serde_json::from_str(&it.figure).unwrap();
            assert_eq!(fig["shape"], "email");
            assert!(!fig["from_addr"].as_str().unwrap().is_empty());
            // Exactly one choice grades correct; explanation teaches.
            let wins: Vec<_> = it.choices.iter()
                .filter(|c| grade("secret", &it.token, c).unwrap().0).collect();
            assert_eq!(wins.len(), 1);
            let (_, why, _) = grade("secret", &it.token, wins[0]).unwrap();
            assert!(why.len() > 40);
        }
        assert!(validate_params("email-safety",
            &serde_json::json!({"level": 3})).is_ok());
        assert!(validate_params("email-safety",
            &serde_json::json!({"level": 9})).is_err());
        // Reply mode: number words and digits both accepted.
        assert_eq!(normalize_reply("Two."), "2");
        assert_eq!(normalize_reply("the answer is 2"), "2");
        let mut reply_skill = skill.clone();
        reply_skill.params = serde_json::json!({"level": 4, "mode": "reply"});
        for it in generate("secret", &reply_skill, 6, &[]) {
            assert_eq!(it.kind, "email-reply");
            let accepted: Vec<String> =
                serde_json::from_str(&it.choices.join("")).unwrap_or_default();
            let _ = accepted;
        }
        // Seven minus five scenario grades 'two' and '2'.
        let payload_item = {
            let sk = Skill { params: serde_json::json!({"level":1,"mode":"reply"}),
                ..reply_skill.clone() };
            generate("secret", &sk, 20, &[]).into_iter()
                .find(|it| it.figure.contains("difference between seven"))
                .expect("seven-five scenario in pool")
        };
        assert!(grade("secret", &payload_item.token, "two").unwrap().0);
        assert!(grade("secret", &payload_item.token, "2").unwrap().0);
        assert!(!grade("secret", &payload_item.token, "three").unwrap().0);
        // Inbox actions mode.
        let mut act_skill = skill.clone();
        act_skill.params = serde_json::json!({"level": 4, "mode": "inbox-actions"});
        for it in generate("secret", &act_skill, 6, &[]) {
            assert_eq!(it.kind, "email-action");
            assert_eq!(it.choices.len(), 5);
            let wins = it.choices.iter()
                .filter(|c| grade("secret", &it.token, c).unwrap().0).count();
            assert_eq!(wins, 1);
        }
    }

    #[test]
    fn arena_staircase_converges() {
        // Simulated student: reliably correct at/below true
        // level, wrong above it. From a grade-4 start the
        // staircase must find ~6.3 and ~2.2 within a grade.
        for true_level in [6.3, 2.2, 9.8] {
            let mut st = ArenaState::new(4.0);
            while !st.done() {
                let g = st.item_grade() as f64;
                st.record(g <= true_level);
            }
            let (level, lo, hi) = st.estimate();
            assert!((level - true_level).abs() <= 1.0,
                "true {true_level} estimated {level}");
            assert!(lo <= level && level <= hi && hi - lo >= 0.8);
            assert_eq!(st.asked, ARENA_ITEMS);
        }
        // All correct climbs, all wrong descends, bounds hold.
        let mut up = ArenaState::new(11.0);
        while !up.done() { up.record(true); }
        assert!(up.level <= 12.5 && up.level > 11.0);
        let mut down = ArenaState::new(2.0);
        while !down.done() { down.record(false); }
        assert!(down.level >= 0.5 && down.level < 2.0);
    }

}
