//! The languages of the server's own pages and mail (protocol 6.4a).
//!
//! One small catalog, English, Spanish and Catalan, kept here and not in the
//! client's catalogs. A key has all three texts by construction (one row, three
//! columns); the tests check that none is empty and that every language uses
//! the same `{placeholders}`. The language of a page comes from
//! `Accept-Language` (q-values honoured, read up to a bound), else the
//! organisation default, else English; mail uses the recipient's own
//! preference when known (`users.locale`), else the default.

use std::collections::HashSet;
use std::future::Future;

/// A language the server has texts for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
pub enum Lang {
    #[default]
    En,
    Es,
    Ca,
}

/// Bounds on what is read of `Accept-Language`.
const MAX_HEADER_BYTES: usize = 512;
const MAX_ENTRIES: usize = 24;

impl Lang {
    pub const ALL: [Lang; 3] = [Lang::En, Lang::Es, Lang::Ca];

    pub fn code(self) -> &'static str {
        match self {
            Lang::En => "en",
            Lang::Es => "es",
            Lang::Ca => "ca",
        }
    }

    /// Exactly `en`, `es` or `ca` (what a setting may hold).
    pub fn from_code(c: &str) -> Option<Lang> {
        Lang::ALL.into_iter().find(|l| l.code() == c)
    }

    /// The language of a tag such as `es`, `es-MX` or `ca_ES`; case ignored.
    pub fn from_tag(tag: &str) -> Option<Lang> {
        let primary = tag.split(['-', '_']).next()?;
        if primary.len() != 2 {
            return None;
        }
        Lang::ALL
            .into_iter()
            .find(|l| l.code().eq_ignore_ascii_case(primary))
    }
}

/// The best language of an `Accept-Language` value: highest q wins, the
/// header's order breaks ties, `q=0` and unknown tags are skipped. Reads at
/// most [`MAX_HEADER_BYTES`] bytes and [`MAX_ENTRIES`] entries.
pub fn parse_accept_language(h: &str) -> Option<Lang> {
    let mut end = h.len().min(MAX_HEADER_BYTES);
    while !h.is_char_boundary(end) {
        end -= 1;
    }
    let mut best: Option<(f32, Lang)> = None;
    for entry in h[..end].split(',').take(MAX_ENTRIES) {
        let mut parts = entry.split(';');
        let tag = parts.next().unwrap_or("").trim();
        let Some(lang) = Lang::from_tag(tag) else {
            continue;
        };
        let mut q = 1.0f32;
        for p in parts {
            if let Some(v) = p.trim().strip_prefix("q=")
                && let Ok(n) = v.trim().parse::<f32>()
                && n.is_finite()
            {
                q = n.clamp(0.0, 1.0);
            }
        }
        if q > 0.0 && best.is_none_or(|(bq, _)| q > bq) {
            best = Some((q, lang));
        }
    }
    best.map(|(_, l)| l)
}

/// The language of a stored preference (`users.locale`, possibly a full tag).
pub fn from_stored(s: Option<&str>) -> Option<Lang> {
    s.and_then(Lang::from_tag)
}

tokio::task_local! {
    /// The page language, and whether the request itself asked for it.
    static CURRENT: (Lang, bool);
}

/// The language of the page being rendered (English outside a page request).
pub fn current() -> Lang {
    CURRENT.try_with(|l| l.0).unwrap_or_default()
}

/// The language the request itself asked for with `Accept-Language`, if any
/// (not the organisation default): what is kept as a member's preference at
/// sign-in.
pub fn asked() -> Option<Lang> {
    CURRENT.try_with(|l| l.1.then_some(l.0)).ok().flatten()
}

/// Runs `f` with `lang` as the page language.
pub async fn scope<F: Future>(lang: Lang, asked: bool, f: F) -> F::Output {
    CURRENT.scope((lang, asked), f).await
}

/// The text of `key` in `lang`; English when the key has none, the key itself
/// when it is unknown (a bug the tests catch).
pub fn text(lang: Lang, key: &str) -> &str {
    match CATALOG.iter().find(|r| r.0 == key) {
        Some(r) => match lang {
            Lang::En => r.1,
            Lang::Es if !r.2.is_empty() => r.2,
            Lang::Ca if !r.3.is_empty() => r.3,
            _ => r.1,
        },
        None => key,
    }
}

/// One line of plain words per scope, in each language: `{ scope: { en, es,
/// ca } }` for the scopes given (the admin app list shows them).
pub fn scope_descriptions(scopes: &[String]) -> serde_json::Value {
    let mut m = serde_json::Map::new();
    for s in scopes {
        if !crate::auth::scopes::NAMED.contains(&s.as_str()) {
            continue;
        }
        let key = format!("scope.{s}");
        m.insert(
            s.clone(),
            serde_json::json!({
                "en": text(Lang::En, &key),
                "es": text(Lang::Es, &key),
                "ca": text(Lang::Ca, &key),
            }),
        );
    }
    serde_json::Value::Object(m)
}

/// The text of `key` with each `{name}` replaced (plain text, for mail).
pub fn plain(lang: Lang, key: &str, vars: &[(&str, &str)]) -> String {
    let mut s = text(lang, key).to_owned();
    for (k, v) in vars {
        s = s.replace(&format!("{{{k}}}"), v);
    }
    s
}

/// The text of `key` in the page language.
pub fn t(key: &str) -> &str {
    text(current(), key)
}

/// Every key of the catalog.
pub fn keys() -> impl Iterator<Item = &'static str> {
    CATALOG.iter().map(|r| r.0)
}

/// The `{names}` a text uses.
pub fn placeholders(s: &str) -> HashSet<String> {
    let mut out = HashSet::new();
    let mut rest = s;
    while let Some(i) = rest.find('{') {
        let Some(j) = rest[i..].find('}') else { break };
        out.insert(rest[i + 1..i + j].to_owned());
        rest = &rest[i + j + 1..];
    }
    out
}

/// The raw columns of a key: English, Spanish, Catalan.
pub fn row(key: &str) -> Option<[&'static str; 3]> {
    CATALOG.iter().find(|r| r.0 == key).map(|r| [r.1, r.2, r.3])
}

/// `(key, English, Spanish, Catalan)`. Texts are plain; pages escape them.
static CATALOG: &[(&str, &str, &str, &str)] = &[
    // ---- pages: general
    (
        "p.invalid_request.title",
        "Sign-in request not valid",
        "Solicitud de inicio de sesión no válida",
        "Sol·licitud d'inici de sessió no vàlida",
    ),
    (
        "p.invalid_request.text",
        "This sign-in request is not valid. Go back to the app and start again.",
        "Esta solicitud de inicio de sesión no es válida. Vuelve a la aplicación y empieza de nuevo.",
        "Aquesta sol·licitud d'inici de sessió no és vàlida. Torna a l'aplicació i comença de nou.",
    ),
    (
        "p.expired.title",
        "Session expired",
        "Sesión caducada",
        "Sessió caducada",
    ),
    (
        "p.expired.text",
        "This page has expired or is not valid. Go back and reload it, or start again from the app.",
        "Esta página ha caducado o no es válida. Vuelve atrás y recárgala, o empieza de nuevo desde la aplicación.",
        "Aquesta pàgina ha caducat o no és vàlida. Torna enrere i recarrega-la, o comença de nou des de l'aplicació.",
    ),
    (
        "p.opened.title",
        "Open this page directly",
        "Abre esta página directamente",
        "Obre aquesta pàgina directament",
    ),
    (
        "p.opened.text",
        "This page was opened from another page, which is not allowed. Open this page directly, or start again from the app.",
        "Esta página se ha abierto desde otra página, y eso no está permitido. Ábrela directamente o empieza de nuevo desde la aplicación.",
        "Aquesta pàgina s'ha obert des d'una altra pàgina, i això no està permès. Obre-la directament o comença de nou des de l'aplicació.",
    ),
    (
        "p.too_many.title",
        "Too many attempts",
        "Demasiados intentos",
        "Massa intents",
    ),
    (
        "p.too_many.text",
        "Too many attempts. Try again in {secs} seconds.",
        "Demasiados intentos. Vuelve a intentarlo en {secs} segundos.",
        "Massa intents. Torna-ho a provar d'aquí a {secs} segons.",
    ),
    (
        "p.unavailable.title",
        "Sign-in is unavailable",
        "El inicio de sesión no está disponible",
        "L'inici de sessió no està disponible",
    ),
    (
        "p.try_again.text",
        "Try again in a moment.",
        "Vuelve a intentarlo en un momento.",
        "Torna-ho a provar d'aquí a un moment.",
    ),
    (
        "p.error.title",
        "Something went wrong",
        "Algo ha salido mal",
        "Alguna cosa ha anat malament",
    ),
    (
        "p.not_found.title",
        "Not found",
        "No encontrado",
        "No trobat",
    ),
    (
        "p.not_found.text",
        "There is nothing here.",
        "Aquí no hay nada.",
        "Aquí no hi ha res.",
    ),
    // ---- pages: sign in
    (
        "p.signin.title",
        "Sign in",
        "Iniciar sesión",
        "Inicia la sessió",
    ),
    (
        "p.signin.password_off",
        "Password sign-in is not enabled on this server.",
        "El inicio de sesión con contraseña no está activado en este servidor.",
        "L'inici de sessió amb contrasenya no està activat en aquest servidor.",
    ),
    (
        "p.signin.identifier",
        "Handle or email address",
        "Identificador o correo electrónico",
        "Identificador o correu electrònic",
    ),
    ("p.password", "Password", "Contraseña", "Contrasenya"),
    (
        "p.signin.button",
        "Sign in",
        "Iniciar sesión",
        "Inicia la sessió",
    ),
    (
        "p.signin.forgot",
        "Forgot your password?",
        "¿Has olvidado tu contraseña?",
        "Has oblidat la contrasenya?",
    ),
    (
        "p.signin.create",
        "Create an account",
        "Crear una cuenta",
        "Crea un compte",
    ),
    (
        "p.email",
        "Email address",
        "Correo electrónico",
        "Correu electrònic",
    ),
    (
        "p.signin.email_me",
        "Email me a code",
        "Envíame un código por correo",
        "Envia'm un codi per correu",
    ),
    (
        "p.signin.bad_credentials",
        "The handle, email address or password is not right.",
        "El identificador, el correo o la contraseña no son correctos.",
        "L'identificador, el correu o la contrasenya no són correctes.",
    ),
    (
        "p.signin.passkey_hint",
        "Or use a passkey.",
        "O usa una clave de acceso.",
        "O fes servir una clau d'accés.",
    ),
    (
        "p.signin.passkey_button",
        "Sign in with a passkey",
        "Iniciar sesión con una clave de acceso",
        "Inicia la sessió amb una clau d'accés",
    ),
    (
        "p.signin.method_refused",
        "The sign-in was not accepted. Try again, or sign in another way.",
        "El inicio de sesión no se ha aceptado. Inténtalo de nuevo o inicia sesión de otra forma.",
        "L'inici de sessió no s'ha acceptat. Torna-ho a provar o inicia la sessió d'una altra manera.",
    ),
    (
        "p.signin.method_unavailable",
        "This way to sign in is not available right now. Try again, or sign in another way.",
        "Esta forma de iniciar sesión no está disponible ahora. Inténtalo de nuevo o inicia sesión de otra forma.",
        "Aquesta manera d'iniciar la sessió no està disponible ara. Torna-ho a provar o inicia la sessió d'una altra manera.",
    ),
    (
        "p.leaving.title",
        "Continue to sign in",
        "Continúa para iniciar sesión",
        "Continua per iniciar la sessió",
    ),
    (
        "p.leaving.text",
        "Your browser is being sent to the page where you sign in. If nothing happens, use the link.",
        "Tu navegador va a la página donde inicias sesión. Si no pasa nada, usa el enlace.",
        "El navegador va a la pàgina on inicies la sessió. Si no passa res, fes servir l'enllaç.",
    ),
    ("p.leaving.link", "Continue", "Continuar", "Continua"),
    // ---- pages: email code and second factor
    (
        "p.email_code.title",
        "Email code",
        "Código por correo",
        "Codi per correu",
    ),
    (
        "p.email_code.hint",
        "If that address has an account, we have emailed it a six-digit code. It works once, for 10 minutes.",
        "Si esa dirección tiene una cuenta, le hemos enviado un código de seis dígitos. Sirve una vez, durante 10 minutos.",
        "Si aquesta adreça té un compte, li hem enviat un codi de sis dígits. Serveix una vegada, durant 10 minuts.",
    ),
    ("p.code", "Code", "Código", "Codi"),
    (
        "p.code.bad",
        "That code is not right or has expired.",
        "Ese código no es correcto o ha caducado.",
        "Aquest codi no és correcte o ha caducat.",
    ),
    (
        "p.second.title",
        "Second factor",
        "Segundo factor",
        "Segon factor",
    ),
    (
        "p.second.hint",
        "Enter the six-digit code from your authenticator app, or one of your recovery codes.",
        "Introduce el código de seis dígitos de tu aplicación de autenticación, o uno de tus códigos de recuperación.",
        "Introdueix el codi de sis dígits de la teva aplicació d'autenticació, o un dels teus codis de recuperació.",
    ),
    ("p.second.button", "Verify", "Verificar", "Verifica"),
    (
        "p.second.bad",
        "That code is not right.",
        "Ese código no es correcto.",
        "Aquest codi no és correcte.",
    ),
    // ---- pages: continue and consent
    ("p.continue.title", "Continue", "Continuar", "Continua"),
    (
        "p.continue.ask",
        "Continue to the Parla app?",
        "¿Continuar a la aplicación Parla?",
        "Continuar a l'aplicació Parla?",
    ),
    ("p.continue.button", "Continue", "Continuar", "Continua"),
    ("p.cancel", "Cancel", "Cancelar", "Cancel·la"),
    (
        "p.switch",
        "Use another account",
        "Usar otra cuenta",
        "Fes servir un altre compte",
    ),
    (
        "p.consent.title",
        "Add an integration",
        "Añadir una integración",
        "Afegeix una integració",
    ),
    ("p.sensitive", "Sensitive", "Sensible", "Sensible"),
    ("p.optional", "(optional)", "(opcional)", "(opcional)"),
    (
        "p.guest.title",
        "Guest links",
        "Enlaces para invitados",
        "Enllaços per a convidats",
    ),
    (
        "p.guest.off",
        "Guest links are not available on this server.",
        "Los enlaces para invitados no están disponibles en este servidor.",
        "Els enllaços per a convidats no estan disponibles en aquest servidor.",
    ),
    (
        "p.guest.bad",
        "This link does not work. Ask the person who invited you for a new one.",
        "Este enlace no funciona. Pide uno nuevo a quien te invitó.",
        "Aquest enllaç no funciona. Demana'n un de nou a qui t'ha convidat.",
    ),
    (
        "p.consent.signed_in",
        "Signed in as {who}.",
        "Has iniciado sesión como {who}.",
        "Has iniciat la sessió com a {who}.",
    ),
    (
        "p.consent.text",
        "{client} asks to be added to the workspace {workspace} as a bot with this access:",
        "{client} pide que se le añada al espacio de trabajo {workspace} como bot con este acceso:",
        "{client} demana que se l'afegeixi a l'espai de treball {workspace} com a bot amb aquest accés:",
    ),
    (
        "p.installed.text",
        "{client} is already installed in the workspace {workspace}, by someone else. You cannot install it again from this page.",
        "{client} ya está instalada en el espacio de trabajo {workspace}, por otra persona. No puedes volver a instalarla desde esta página.",
        "{client} ja està instal·lada a l'espai de treball {workspace}, per una altra persona. No la pots tornar a instal·lar des d'aquesta pàgina.",
    ),
    (
        "p.installed.next",
        "Ask the person who installed it to install it again. Or an administrator can uninstall it first, in a session with the admin scope (a browser session does not have it), and then install it: the app gets a new bot.",
        "Pide a quien la instaló que vuelva a instalarla. O bien un administrador puede desinstalarla antes, en una sesión con el ámbito admin (una sesión del navegador no lo tiene), y después instalarla: la aplicación recibe un bot nuevo.",
        "Demana a qui la va instal·lar que la torni a instal·lar. O bé un administrador la pot desinstal·lar abans, en una sessió amb l'àmbit admin (una sessió del navegador no el té), i després instal·lar-la: l'aplicació rep un bot nou.",
    ),
    ("p.allow", "Allow", "Permitir", "Permet"),
    ("p.deny", "Deny", "Denegar", "Denega"),
    (
        "scope.history_read",
        "Read messages and threads in the conversations it is added to",
        "Leer mensajes e hilos de las conversaciones a las que se añade",
        "Llegir missatges i fils de les converses a les quals s'afegeix",
    ),
    (
        "scope.channels_read",
        "See the list of conversations and their details",
        "Ver la lista de conversaciones y sus detalles",
        "Veure la llista de converses i els seus detalls",
    ),
    (
        "scope.channels_manage",
        "Create, rename, archive and set up conversations, and add or remove members",
        "Crear, renombrar, archivar y configurar conversaciones, y añadir o quitar miembros",
        "Crear, canviar el nom, arxivar i configurar converses, i afegir o treure membres",
    ),
    (
        "scope.chat_write",
        "Post, edit and delete its own messages, including private replies",
        "Publicar, editar y borrar sus propios mensajes, también respuestas privadas",
        "Publicar, editar i esborrar els seus propis missatges, també respostes privades",
    ),
    (
        "scope.reactions_read",
        "See reactions on messages",
        "Ver las reacciones a los mensajes",
        "Veure les reaccions als missatges",
    ),
    (
        "scope.reactions_write",
        "Add and remove its own reactions",
        "Añadir y quitar sus propias reacciones",
        "Afegir i treure les seves pròpies reaccions",
    ),
    (
        "scope.pins_read",
        "See pinned messages",
        "Ver los mensajes fijados",
        "Veure els missatges fixats",
    ),
    (
        "scope.pins_write",
        "Pin and unpin messages",
        "Fijar y soltar mensajes",
        "Fixar i deixar anar missatges",
    ),
    (
        "scope.users_read",
        "See the member directory and profiles, without email addresses",
        "Ver el directorio de miembros y sus perfiles, sin direcciones de correo",
        "Veure el directori de membres i els seus perfils, sense adreces de correu",
    ),
    (
        "scope.users_email_read",
        "See the email addresses of members",
        "Ver las direcciones de correo de los miembros",
        "Veure les adreces de correu dels membres",
    ),
    (
        "scope.usergroups_read",
        "See user groups and their members",
        "Ver los grupos de usuarios y sus miembros",
        "Veure els grups d'usuaris i els seus membres",
    ),
    (
        "scope.usergroups_write",
        "Create and change user groups and their members",
        "Crear y cambiar grupos de usuarios y sus miembros",
        "Crear i canviar grups d'usuaris i els seus membres",
    ),
    (
        "scope.files_read",
        "See and download files and documents",
        "Ver y descargar archivos y documentos",
        "Veure i baixar fitxers i documents",
    ),
    (
        "scope.files_write",
        "Upload, change and delete files",
        "Subir, cambiar y borrar archivos",
        "Pujar, canviar i esborrar fitxers",
    ),
    (
        "scope.reminders_write",
        "Create and manage reminders",
        "Crear y gestionar recordatorios",
        "Crear i gestionar recordatoris",
    ),
    (
        "scope.emoji_read",
        "See the custom emoji of the workspace",
        "Ver los emojis personalizados del espacio de trabajo",
        "Veure els emojis personalitzats de l'espai de treball",
    ),
    (
        "scope.dnd_read",
        "See who has do not disturb on",
        "Ver quién tiene activado no molestar",
        "Veure qui té activat no molestar",
    ),
    (
        "scope.commands",
        "Register slash commands and answer them",
        "Registrar comandos con barra y responderlos",
        "Registrar ordres amb barra i respondre-les",
    ),
    (
        "scope.subscriptions",
        "Receive events at a web address you do not control",
        "Recibir eventos en una dirección web que no controlas",
        "Rebre esdeveniments en una adreça web que no controles",
    ),
    (
        "scope.views_write",
        "Open forms and show the app home view",
        "Abrir formularios y mostrar la vista de inicio de la aplicación",
        "Obrir formularis i mostrar la vista d'inici de l'aplicació",
    ),
    (
        "scope.workflow_steps",
        "Provide steps for workflows and complete them",
        "Aportar pasos a los flujos de trabajo y completarlos",
        "Aportar passos als fluxos de treball i completar-los",
    ),
    (
        "scope.lists_read",
        "See lists and their rows",
        "Ver listas y sus filas",
        "Veure llistes i les seves files",
    ),
    (
        "scope.lists_write",
        "Create and change lists and their rows",
        "Crear y cambiar listas y sus filas",
        "Crear i canviar llistes i les seves files",
    ),
    (
        "scope.documents_write",
        "Create and change documents and snippets",
        "Crear y cambiar documentos y fragmentos",
        "Crear i canviar documents i fragments",
    ),
    (
        "scope.emoji_write",
        "Add and remove custom emoji",
        "Añadir y quitar emoji personalizados",
        "Afegir i treure emojis personalitzats",
    ),
    (
        "scope.profile_write",
        "Change your own profile, status and account settings",
        "Cambiar tu perfil, estado y ajustes de cuenta",
        "Canviar el teu perfil, estat i ajustos del compte",
    ),
    (
        "scope.unknown",
        "Unknown access",
        "Acceso desconocido",
        "Accés desconegut",
    ),
    (
        "p.user_consent.title",
        "Let an app act for you",
        "Permitir que una aplicación actúe por ti",
        "Permet que una aplicació actuï per tu",
    ),
    (
        "p.user_consent.text",
        "{client} asks to act for you in the workspace {workspace} with this access:",
        "{client} pide actuar por ti en el espacio de trabajo {workspace} con este acceso:",
        "{client} demana actuar per tu a l'espai de treball {workspace} amb aquest accés:",
    ),
    (
        "p.user_consent.hint",
        "It can never do more than you can. You can remove its access at any time in your settings.",
        "Nunca podrá hacer más que tú. Puedes quitarle el acceso en cualquier momento desde tus ajustes.",
        "Mai no podrà fer més que tu. Pots treure-li l'accés en qualsevol moment des dels teus ajustos.",
    ),
    (
        "user_scope.status_write",
        "Set and clear your status",
        "Cambiar y borrar tu estado",
        "Canviar i esborrar el teu estat",
    ),
    (
        "user_scope.search_read",
        "Search messages, files and conversations as you",
        "Buscar mensajes, archivos y conversaciones como tú",
        "Cercar missatges, fitxers i converses com tu",
    ),
    (
        "user_scope.post_as_user",
        "Post messages as you",
        "Publicar mensajes como tú",
        "Publicar missatges com tu",
    ),
    (
        "user_scope.conversations_read",
        "See the list of your conversations",
        "Ver la lista de tus conversaciones",
        "Veure la llista de les teves converses",
    ),
    // ---- pages: setup
    (
        "p.setup.title",
        "Set up the server",
        "Configurar el servidor",
        "Configura el servidor",
    ),
    (
        "p.setup.hint",
        "Enter the setup token printed in the server's log, then create the first workspace and its owner.",
        "Introduce el token de configuración que aparece en el registro del servidor y crea el primer espacio de trabajo y su propietario.",
        "Introdueix el token de configuració que apareix al registre del servidor i crea el primer espai de treball i el seu propietari.",
    ),
    (
        "p.setup.token",
        "Setup token",
        "Token de configuración",
        "Token de configuració",
    ),
    (
        "p.setup.workspace",
        "Workspace name",
        "Nombre del espacio de trabajo",
        "Nom de l'espai de treball",
    ),
    ("p.handle", "Handle", "Identificador", "Identificador"),
    (
        "p.display_name",
        "Display name",
        "Nombre visible",
        "Nom visible",
    ),
    (
        "p.password_new",
        "Password (at least 10 characters)",
        "Contraseña (al menos 10 caracteres)",
        "Contrasenya (almenys 10 caràcters)",
    ),
    (
        "p.setup.button",
        "Create the workspace",
        "Crear el espacio de trabajo",
        "Crea l'espai de treball",
    ),
    (
        "p.setup.done.title",
        "Setup complete",
        "Configuración completa",
        "Configuració completa",
    ),
    (
        "p.setup.done.text",
        "The workspace and its owner were created. Open the Parla app and sign in.",
        "Se han creado el espacio de trabajo y su propietario. Abre la aplicación Parla e inicia sesión.",
        "S'han creat l'espai de treball i el seu propietari. Obre l'aplicació Parla i inicia la sessió.",
    ),
    (
        "p.setup.already",
        "This server is already set up.",
        "Este servidor ya está configurado.",
        "Aquest servidor ja està configurat.",
    ),
    (
        "p.setup.bad_token",
        "The setup token is not right.",
        "El token de configuración no es correcto.",
        "El token de configuració no és correcte.",
    ),
    (
        "p.setup.missing",
        "Enter a workspace name and a valid email address.",
        "Introduce un nombre de espacio de trabajo y un correo válido.",
        "Introdueix un nom d'espai de treball i un correu vàlid.",
    ),
    // ---- pages: account forms
    (
        "p.handle.bad",
        "The handle uses letters, digits, dots, dashes and underscores.",
        "El identificador usa letras, dígitos, puntos, guiones y guiones bajos.",
        "L'identificador fa servir lletres, dígits, punts, guions i guions baixos.",
    ),
    (
        "p.email.bad",
        "Enter a valid email address.",
        "Introduce un correo electrónico válido.",
        "Introdueix un correu electrònic vàlid.",
    ),
    (
        "p.taken",
        "That handle or email address is already taken.",
        "Ese identificador o correo ya está en uso.",
        "Aquest identificador o correu ja està en ús.",
    ),
    (
        "p.handle.retry",
        "Check the handle and try again.",
        "Revisa el identificador y vuelve a intentarlo.",
        "Revisa l'identificador i torna-ho a provar.",
    ),
    (
        "p.invite.title",
        "Accept the invitation",
        "Aceptar la invitación",
        "Accepta la invitació",
    ),
    (
        "p.invite.for",
        "This invitation is for {email}.",
        "Esta invitación es para {email}.",
        "Aquesta invitació és per a {email}.",
    ),
    (
        "p.account.create",
        "Create the account",
        "Crear la cuenta",
        "Crea el compte",
    ),
    (
        "p.invite.done.title",
        "Account created",
        "Cuenta creada",
        "Compte creat",
    ),
    (
        "p.invite.done.text",
        "Your account was created. Open the Parla app and sign in.",
        "Se ha creado tu cuenta. Abre la aplicación Parla e inicia sesión.",
        "S'ha creat el teu compte. Obre l'aplicació Parla i inicia la sessió.",
    ),
    (
        "p.invite.gone.title",
        "Invitation not valid",
        "Invitación no válida",
        "Invitació no vàlida",
    ),
    (
        "p.invite.gone.text",
        "This invitation has expired, was revoked or has already been used. Ask for a new one.",
        "Esta invitación ha caducado, se ha revocado o ya se ha usado. Pide una nueva.",
        "Aquesta invitació ha caducat, s'ha revocat o ja s'ha fet servir. Demana'n una de nova.",
    ),
    // ---- pages: password reset
    (
        "p.reset.title",
        "Reset your password",
        "Restablece tu contraseña",
        "Restableix la contrasenya",
    ),
    (
        "p.reset.send",
        "Send the link",
        "Enviar el enlace",
        "Envia l'enllaç",
    ),
    (
        "p.reset.sent.title",
        "Check your email",
        "Revisa tu correo",
        "Revisa el correu",
    ),
    (
        "p.reset.sent.text",
        "If an account uses that address, a link to reset the password is on its way.",
        "Si una cuenta usa esa dirección, va de camino un enlace para restablecer la contraseña.",
        "Si un compte fa servir aquesta adreça, va de camí un enllaç per restablir la contrasenya.",
    ),
    (
        "p.reset.off.title",
        "Reset not available",
        "Restablecimiento no disponible",
        "Restabliment no disponible",
    ),
    (
        "p.reset.off.text",
        "This server cannot send email. Ask an administrator to reset your password.",
        "Este servidor no puede enviar correo. Pide a un administrador que restablezca tu contraseña.",
        "Aquest servidor no pot enviar correu. Demana a un administrador que restableixi la teva contrasenya.",
    ),
    (
        "p.reset.form.title",
        "Choose a new password",
        "Elige una nueva contraseña",
        "Tria una contrasenya nova",
    ),
    (
        "p.reset.new",
        "New password (at least 10 characters)",
        "Nueva contraseña (al menos 10 caracteres)",
        "Contrasenya nova (almenys 10 caràcters)",
    ),
    (
        "p.reset.change",
        "Change the password",
        "Cambiar la contraseña",
        "Canvia la contrasenya",
    ),
    (
        "p.reset.done.title",
        "Password changed",
        "Contraseña cambiada",
        "Contrasenya canviada",
    ),
    (
        "p.reset.done.text",
        "Your password was changed and every device was signed out. Open the Parla app and sign in.",
        "Se ha cambiado tu contraseña y se ha cerrado la sesión en todos los dispositivos. Abre la aplicación Parla e inicia sesión.",
        "S'ha canviat la teva contrasenya i s'ha tancat la sessió a tots els dispositius. Obre l'aplicació Parla i inicia la sessió.",
    ),
    (
        "p.link.gone.title",
        "Link not valid",
        "Enlace no válido",
        "Enllaç no vàlid",
    ),
    (
        "p.link.gone.text",
        "This link has expired or was already used. Request a new one.",
        "Este enlace ha caducado o ya se usó. Solicita uno nuevo.",
        "Aquest enllaç ha caducat o ja s'ha fet servir. Sol·licita'n un de nou.",
    ),
    // ---- pages: sign-up
    (
        "p.signup.closed.title",
        "Sign-up closed",
        "Registro cerrado",
        "Registre tancat",
    ),
    (
        "p.signup.closed.text",
        "This server does not accept open sign-ups.",
        "Este servidor no admite registros abiertos.",
        "Aquest servidor no admet registres oberts.",
    ),
    (
        "p.signup.send_code",
        "Send a code",
        "Enviar un código",
        "Envia un codi",
    ),
    (
        "p.signup.code_sent",
        "We sent a code to {email}. Enter it below.",
        "Hemos enviado un código a {email}. Introdúcelo abajo.",
        "Hem enviat un codi a {email}. Introdueix-lo a sota.",
    ),
    (
        "p.signup.refused",
        "That email address cannot sign up here.",
        "Ese correo electrónico no puede registrarse aquí.",
        "Aquest correu electrònic no es pot registrar aquí.",
    ),
    // ---- pages: passkeys
    (
        "p.passkeys.title",
        "Passkeys",
        "Claves de acceso",
        "Claus d'accés",
    ),
    (
        "p.passkeys.none",
        "No passkeys yet.",
        "Aún no hay claves de acceso.",
        "Encara no hi ha claus d'accés.",
    ),
    (
        "p.passkeys.added",
        "added {when}",
        "añadida el {when}",
        "afegida el {when}",
    ),
    ("p.name", "Name", "Nombre", "Nom"),
    ("p.rename", "Rename", "Renombrar", "Canvia el nom"),
    ("p.remove", "Remove", "Quitar", "Elimina"),
    (
        "p.passkeys.new_name",
        "Name of the new passkey",
        "Nombre de la nueva clave de acceso",
        "Nom de la clau d'accés nova",
    ),
    (
        "p.passkeys.default_name",
        "Passkey",
        "Clave de acceso",
        "Clau d'accés",
    ),
    (
        "p.passkeys.add",
        "Add a passkey",
        "Añadir una clave de acceso",
        "Afegeix una clau d'accés",
    ),
    (
        "p.passkeys.js_failed",
        "Request failed",
        "La solicitud ha fallado",
        "La sol·licitud ha fallat",
    ),
    (
        "p.passkeys.js_not_added",
        "The passkey was not added.",
        "No se ha añadido la clave de acceso.",
        "No s'ha afegit la clau d'accés.",
    ),
    (
        "p.passkeys.js_not_accepted",
        "The passkey was not accepted.",
        "No se ha aceptado la clave de acceso.",
        "No s'ha acceptat la clau d'accés.",
    ),
    // ---- pages: email notifications
    (
        "p.unsub.title",
        "Email notifications",
        "Notificaciones por correo",
        "Notificacions per correu",
    ),
    (
        "p.unsub.ask",
        "Stop notification emails?",
        "¿Dejar de recibir notificaciones por correo?",
        "Deixar de rebre notificacions per correu?",
    ),
    (
        "p.unsub.button",
        "Stop emails",
        "Dejar de recibir correos",
        "Deixa de rebre correus",
    ),
    ("p.unsub.done.title", "Done", "Hecho", "Fet"),
    (
        "p.unsub.done.text",
        "You will not get notification emails any more.",
        "Ya no recibirás notificaciones por correo.",
        "Ja no rebràs notificacions per correu.",
    ),
    (
        "p.unsub.bad.title",
        "This link does not work",
        "Este enlace no funciona",
        "Aquest enllaç no funciona",
    ),
    (
        "p.unsub.bad.text",
        "It may be incomplete or out of date. You can change email notifications in the app.",
        "Puede que esté incompleto o caducado. Puedes cambiar las notificaciones por correo en la aplicación.",
        "Pot ser que sigui incomplet o caducat. Pots canviar les notificacions per correu a l'aplicació.",
    ),
    (
        "p.unsub.failed.title",
        "Something went wrong",
        "Algo ha fallado",
        "Alguna cosa ha fallat",
    ),
    (
        "p.unsub.failed.text",
        "Your settings did not change. Try the link again in a moment.",
        "Tus ajustes no han cambiado. Vuelve a probar el enlace en un momento.",
        "La configuració no ha canviat. Torna a provar l'enllaç d'aquí a una estona.",
    ),
    // ---- mail
    (
        "m.invite.subject",
        "You are invited to Parla",
        "Te han invitado a Parla",
        "T'han convidat a Parla",
    ),
    (
        "m.invite.body",
        "You have been invited. Accept the invitation here:\n\n{url}\n",
        "Te han invitado. Acepta la invitación aquí:\n\n{url}\n",
        "T'han convidat. Accepta la invitació aquí:\n\n{url}\n",
    ),
    (
        "m.invite_note.subject",
        "You are invited to Parla",
        "Te han invitado a Parla",
        "T'han convidat a Parla",
    ),
    (
        "m.invite_note.body",
        "You have been invited. The person who invited you wrote:\n\n{note}\n\nAccept the invitation here:\n\n{url}\n",
        "Te han invitado. La persona que te invitó escribió:\n\n{note}\n\nAcepta la invitación aquí:\n\n{url}\n",
        "T'han convidat. La persona que t'ha convidat ha escrit:\n\n{note}\n\nAccepta la invitació aquí:\n\n{url}\n",
    ),
    (
        "m.verify.subject",
        "Your Parla verification code",
        "Tu código de verificación de Parla",
        "El teu codi de verificació de Parla",
    ),
    (
        "m.verify.body",
        "Your verification code is {code}. It works for 15 minutes.\n",
        "Tu código de verificación es {code}. Sirve durante 15 minutos.\n",
        "El teu codi de verificació és {code}. Serveix durant 15 minuts.\n",
    ),
    (
        "m.signin.subject",
        "Your Parla sign-in code",
        "Tu código de inicio de sesión de Parla",
        "El teu codi d'inici de sessió de Parla",
    ),
    (
        "m.signin.body",
        "Your sign-in code is {code}. It works once, for 10 minutes. If you did not ask for it, ignore this message.\n",
        "Tu código de inicio de sesión es {code}. Sirve una vez, durante 10 minutos. Si no lo has pedido, ignora este mensaje.\n",
        "El teu codi d'inici de sessió és {code}. Serveix una vegada, durant 10 minuts. Si no l'has demanat, ignora aquest missatge.\n",
    ),
    (
        "m.email_change_self.subject",
        "Confirm your new Parla email address",
        "Confirma tu nueva dirección de correo de Parla",
        "Confirma la teva nova adreça de correu de Parla",
    ),
    (
        "m.email_change_self.body",
        "You asked to use this address for your account. Confirm it with the code {code} (it works for 15 minutes). If you did not ask for it, ignore this message.\n",
        "Has pedido usar esta dirección para tu cuenta. Confírmala con el código {code} (sirve durante 15 minutos). Si no lo has pedido, ignora este mensaje.\n",
        "Has demanat usar aquesta adreça per al teu compte. Confirma-la amb el codi {code} (serveix durant 15 minuts). Si no l'has demanat, ignora aquest missatge.\n",
    ),
    (
        "m.email_change.subject",
        "Confirm your new Parla email address",
        "Confirma tu nueva dirección de correo de Parla",
        "Confirma la teva nova adreça de correu de Parla",
    ),
    (
        "m.email_change.body",
        "An administrator changed the email address of your account to this one. Confirm it with the code {code} (it works for 15 minutes).\n",
        "Un administrador ha cambiado el correo de tu cuenta a este. Confírmalo con el código {code} (sirve durante 15 minutos).\n",
        "Un administrador ha canviat el correu del teu compte per aquest. Confirma'l amb el codi {code} (serveix durant 15 minuts).\n",
    ),
    (
        "m.email_notice.subject",
        "The email address of your Parla account is changing",
        "Cambia el correo de tu cuenta de Parla",
        "Canvia el correu del teu compte de Parla",
    ),
    (
        "m.email_notice.body",
        "An administrator changed the email address of your account. If you did not expect this, contact them.\n",
        "Un administrador ha cambiado el correo de tu cuenta. Si no lo esperabas, ponte en contacto con él.\n",
        "Un administrador ha canviat el correu del teu compte. Si no t'ho esperaves, posa't en contacte amb ell.\n",
    ),
    (
        "m.second_reset.subject",
        "The second factor of your Parla account was reset",
        "Se ha restablecido el segundo factor de tu cuenta de Parla",
        "S'ha restablert el segon factor del teu compte de Parla",
    ),
    (
        "m.second_reset.body",
        "An administrator removed the authenticator and passkeys of your account and signed you out. Sign in again and set up a new second factor. If you did not expect this, contact them.\n",
        "Un administrador ha quitado el autenticador y las claves de acceso de tu cuenta y ha cerrado tu sesión. Inicia sesión de nuevo y configura un segundo factor nuevo. Si no lo esperabas, ponte en contacto con él.\n",
        "Un administrador ha eliminat l'autenticador i les claus d'accés del teu compte i ha tancat la teva sessió. Torna a iniciar la sessió i configura un segon factor nou. Si no t'ho esperaves, posa't en contacte amb ell.\n",
    ),
    (
        "m.reset.subject",
        "Reset your Parla password",
        "Restablece tu contraseña de Parla",
        "Restableix la contrasenya de Parla",
    ),
    (
        "m.reset.body",
        "Someone asked to reset the password of this account. If it was you, open this link within an hour:\n\n{url}\n\nIf not, ignore this message.\n",
        "Alguien ha pedido restablecer la contraseña de esta cuenta. Si has sido tú, abre este enlace en menos de una hora:\n\n{url}\n\nSi no, ignora este mensaje.\n",
        "Algú ha demanat restablir la contrasenya d'aquest compte. Si has estat tu, obre aquest enllaç en menys d'una hora:\n\n{url}\n\nSi no, ignora aquest missatge.\n",
    ),
    (
        "m.digest.subject",
        "You have unread notifications",
        "Tienes notificaciones sin leer",
        "Tens notificacions sense llegir",
    ),
    (
        "m.digest.intro",
        "You have notifications you have not read yet.\n\n",
        "Tienes notificaciones que aún no has leído.\n\n",
        "Tens notificacions que encara no has llegit.\n\n",
    ),
    (
        "m.digest.mention.one",
        "{n} mention",
        "{n} mención",
        "{n} menció",
    ),
    (
        "m.digest.mention.many",
        "{n} mentions",
        "{n} menciones",
        "{n} mencions",
    ),
    (
        "m.digest.direct.one",
        "{n} direct message",
        "{n} mensaje directo",
        "{n} missatge directe",
    ),
    (
        "m.digest.direct.many",
        "{n} direct messages",
        "{n} mensajes directos",
        "{n} missatges directes",
    ),
    (
        "m.digest.list.one",
        "{n} list item",
        "{n} elemento de lista",
        "{n} element de llista",
    ),
    (
        "m.digest.list.many",
        "{n} list items",
        "{n} elementos de lista",
        "{n} elements de llista",
    ),
    (
        "m.digest.outro",
        "\nOpen the app to read them.\n",
        "\nAbre la aplicación para leerlas.\n",
        "\nObre l'aplicació per llegir-les.\n",
    ),
    (
        "m.digest.unsub",
        "\nTo stop these emails: {url}\n",
        "\nPara dejar de recibir estos correos: {url}\n",
        "\nPer deixar de rebre aquests correus: {url}\n",
    ),
    (
        "m.export.subject",
        "Your Parla export is ready",
        "Tu exportación de Parla está lista",
        "La teva exportació de Parla està llesta",
    ),
    (
        "m.export.body",
        "The export you asked for is ready. Download it here:\n\n{url}\n\nThe link works once and for {minutes} minutes.\n",
        "La exportación que pediste está lista. Descárgala aquí:\n\n{url}\n\nEl enlace sirve una vez y durante {minutes} minutos.\n",
        "L'exportació que vas demanar està llesta. Baixa-la aquí:\n\n{url}\n\nL'enllaç serveix una vegada i durant {minutes} minuts.\n",
    ),
    (
        "m.test.subject",
        "Parla test message",
        "Mensaje de prueba de Parla",
        "Missatge de prova de Parla",
    ),
    (
        "m.test.body",
        "This is a test message from your Parla server. Mail delivery works.\n",
        "Este es un mensaje de prueba de tu servidor Parla. El envío de correo funciona.\n",
        "Aquest és un missatge de prova del teu servidor Parla. L'enviament de correu funciona.\n",
    ),
    (
        "m.passkey.subject",
        "A passkey was added to your account",
        "Se ha añadido una clave de acceso a tu cuenta",
        "S'ha afegit una clau d'accés al teu compte",
    ),
    (
        "m.passkey.body",
        "A passkey named \"{name}\" was added to your account.\n\nIf this was not you, sign in, remove the passkey and change your password.\n",
        "Se ha añadido a tu cuenta una clave de acceso llamada \"{name}\".\n\nSi no has sido tú, inicia sesión, quita la clave de acceso y cambia tu contraseña.\n",
        "S'ha afegit al teu compte una clau d'accés anomenada \"{name}\".\n\nSi no has estat tu, inicia la sessió, elimina la clau d'accés i canvia la contrasenya.\n",
    ),
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parsing_is_bounded_and_honours_q() {
        assert_eq!(parse_accept_language("ca;q=0.8, es;q=0.9"), Some(Lang::Es));
        assert_eq!(parse_accept_language("es;q=0, en"), Some(Lang::En));
        assert_eq!(parse_accept_language("*"), None);
        assert_eq!(parse_accept_language("fr"), None);
        assert_eq!(parse_accept_language("ca_ES"), Some(Lang::Ca));
        let long = format!("{}ca", "xx, ".repeat(300));
        assert_eq!(parse_accept_language(&long), None);
    }

    #[test]
    fn every_key_has_every_language_with_the_same_placeholders() {
        let mut seen = HashSet::new();
        for k in keys() {
            assert!(seen.insert(k), "duplicate key {k}");
            let cols = row(k).unwrap();
            for (l, c) in Lang::ALL.iter().zip(cols) {
                assert!(!c.is_empty(), "{k} has no {} text", l.code());
            }
            for c in &cols[1..] {
                assert_eq!(placeholders(c), placeholders(cols[0]), "{k}");
            }
        }
    }
}
