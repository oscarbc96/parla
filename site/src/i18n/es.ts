import type { Ui } from "@/i18n/ui";

export const es: Ui = {
  nav: {
    main: "Principal",
    docs: "Documentación",
    changelog: "Novedades",
    download: "Descargas",
    github: "GitHub",
    openMenu: "Abrir menú",
    closeMenu: "Cerrar menú",
    product: "Producto",
    more: "Más",
    getParla: "Consigue Parla",
    getParlaIphone: "Consigue Parla para iPhone",
    getParlaAndroid: "Consigue Parla para Android",
    starGithub: "Danos una estrella en GitHub",
    downloadButton: "Descargar",
    features: "Funciones",
    apps: "Aplicaciones",
    providers: "Servicios",
    plugins: "Plugins",
    selfHost: "Alojamiento propio",
  },
  footer: {
    license: "Parla es código abierto bajo MPL-2.0.",
    source: "Código en GitHub",
    privacy: "Privacidad",
    codeSigning: "Política de firma de código",
    llms: "llms.txt",
    colophon: "Este sitio está hecho con Astro y Fumadocs.",
  },
  docsTitle: "Documentación",
  language: "Idioma",
  home: {
    title: "Parla: un cliente de chat de escritorio nativo y rápido",
    description:
      "Cliente de chat de escritorio libre y de código abierto que funciona con Slack y con Parla Server. Poca memoria, varios espacios, teclado primero y servidor MCP local.",
    kicker: "Chat de escritorio de código abierto",
    heading: "El chat de tu equipo.",
    headingAccent: "Slack o tu propio servidor.",
    lede: "Parla es un cliente de escritorio nativo y rápido, escrito en Rust y dibujado de forma nativa, sin webview residente ni entorno de ejecución de JavaScript. Funciona con Slack y con Parla Server, que puedes alojar tú. Todos los espacios siguen con la sesión iniciada y todo se maneja con el teclado.",
    docsButton: "Documentación",
    sourceButton: "Código en GitHub",
    status: "En desarrollo",
    statusText: "Compilaciones para macOS, Windows y Linux en GitHub Releases.",
    statusLink: "Compílalo desde el código fuente",
    platform:
      "macOS 14 o posterior (Apple silicon e Intel), Windows (x64 y ARM64) y Linux (x86_64 y arm64).",
    heroCaption:
      "Un hilo abierto junto a su conversación, con la barra lateral a la izquierda.",
    featuresLabel: "Qué se propone Parla",
    featuresHeading: "Hecho para quien vive en el chat.",
    features: [
      {
        title: "Velocidad nativa",
        text: "GPUI dibuja en la GPU. Los mensajes, el cambio de conversación y la búsqueda no esperan a ningún motor de navegador.",
        linkText: "Instalar Parla",
      },
      {
        title: "Poca memoria",
        text: "Un proceso, un hilo de interfaz y una caché local cifrada con el tamaño que elijas.",
        linkText: "Sin conexión y caché",
      },
      {
        title: "Varios espacios de trabajo",
        text: "Todos los espacios siguen con la sesión iniciada a la vez, con un selector, insignias por espacio y una única vista de no leídos.",
        linkText: "Espacios y barra lateral",
      },
      {
        title: "Pensado para el teclado",
        text: "Selector rápido, paleta de comandos, salto al siguiente no leído y un mapa de teclas en JSONC donde cada acción tiene un nombre estable.",
        linkText: "Ajustes y mapa de teclas",
      },
      {
        title: "Llamadas en directo",
        text: "Las llamadas activas aparecen en la barra lateral y en una barra de llamada. Una llamada entrante suena y se puede aceptar o rechazar.",
        linkText: "Llamadas en el chat",
      },
      {
        title: "Archivos y vistas previas",
        text: "Las imágenes y el vídeo se previsualizan en el chat, los PDF muestran la imagen de vista previa que aporta el servicio, los envíos admiten archivos de hasta 1 GB y los clips se abren en la app.",
        linkText: "Archivos y clips",
      },
      {
        title: "Notificaciones discretas",
        text: "Pausa todo, elige un nivel por conversación y mantén en silencio los chats silenciados. La notificación dice quién y dónde.",
        linkText: "Reglas de notificación",
      },
      {
        title: "Servidor MCP local",
        text: "Los agentes de IA de la misma máquina leen tus sesiones y escriben solo con confirmación. Desactivado por defecto y solo local.",
      },
      {
        title: "Código abierto",
        text: "MPL-2.0, un único repositorio. Las compilaciones para macOS, Windows y Linux están en GitHub Releases. El SDK de plugins es Apache-2.0 OR MIT.",
        linkText: "Leer el código",
      },
    ],
    downloadHeading: "Prueba Parla en tu ordenador.",
    downloadText:
      "Hay compilaciones para macOS, Windows y Linux en GitHub Releases. También puedes compilarlo desde el código fuente.",
    themesLabel: "Hazlo tuyo",
    themesTitle: "Tus colores, en un archivo que puedes compartir.",
    themesTextBefore:
      "Los temas son archivos JSON con la misma forma general que los temas de Zed. Deja uno en ",
    themesTextAfter:
      " y se recarga en caliente. Cambia un solo token o toda la paleta y envía el archivo a tu equipo.",
    themesLight: "Parla Light",
    themesDark: "Parla Dark",
    themesDefault: "Predeterminado",
    themesPresets: "Acentos predefinidos",
    themesFile: "themes/priya.json",
    themesLink: "Apariencia en la documentación",
    extLabel: "Amplíalo",
    extTitle: "Amplíalo sin entregar tu sesión.",
    extText:
      "Los plugins se ejecutan como WebAssembly en un entorno aislado con los permisos que declaran y nunca ven el token de tu sesión. Un servidor MCP local permite que los agentes de IA de este equipo lean, y escriban solo después de que lo confirmes.",
    extPluginsTitle: "Plugins",
    extPluginsText:
      "Los plugins oficiales añaden búsqueda de GIF, vistas previas de enlaces de GitHub, Linear, Jira y Notion, y pizarras de Excalidraw. Instálalos desde Ajustes. SDK bajo Apache-2.0 OR MIT.",
    extMcpTitle: "Servidor MCP local",
    extMcpText:
      "Desactivado por defecto y solo local. Cada escritura se confirma por defecto y queda registrada en un registro de auditoría.",
    extKeymapTitle: "Mapa de teclas",
    extKeymapText:
      "Un mapa de teclas JSONC donde cada acción tiene un nombre estable, para que plugins y personas asignen lo mismo.",
    buildButton: "Compilar desde el código fuente",
    releasesButton: "Versiones en GitHub",
    changelogButton: "Novedades",
    allDownloads: "Todas las opciones de descarga",
    heroAlt:
      "Un hilo abierto junto a su conversación en Parla: el mensaje original y dos respuestas, con la barra lateral a la izquierda.",
    galleryLabel: "Parla de un vistazo",
    gallery: [
      {
        shot: "search",
        title: "Búsqueda que se queda en la conversación",
        text: "Pulsa cmd-shift-f para buscar en los mensajes guardados en este dispositivo y después en el proveedor. Filtros como in:, from: y has: funcionan como palabras.",
        alt: "El panel de búsqueda junto a una conversación: resultados de 'cache' con las palabras coincidentes resaltadas.",
      },
      {
        shot: "switcher",
        title: "Salta a cualquier sitio con el teclado",
        text: "El selector rápido encuentra una conversación de cualquier espacio de trabajo con sesión iniciada mientras escribes.",
        alt: "El selector rápido abierto sobre una conversación, con los canales que coinciden con 'gen' en dos espacios de trabajo.",
      },
      {
        shot: "live-call",
        title: "Llamadas en directo de un vistazo",
        text: "Un punto verde en la barra lateral, una barra con quién participa y un botón Unirse, y tarjetas en la conversación.",
        alt: "Una conversación con una llamada en curso: un punto verde en la barra lateral, una barra con las personas que participan y un botón Unirse, y tarjetas de llamada en la conversación.",
      },
    ],
    connectLabel: "Cómo se conecta",
    connectHeading: "Directo al servicio que usas.",
    connectText:
      "Con Slack, Parla inicia sesión con el token y la cookie de tu propia sesión web y habla directamente con Slack. No hay que crear ninguna app de Slack y el proyecto no tiene ningún servidor. Es un método no oficial con riesgos reales, así que lee antes la guía de inicio de sesión. Con Parla Server, Parla habla con el servidor que gestionas tú o tu organización.",
    connectBullet1:
      "Almacén local cifrado y una caché con el tamaño que elijas",
    connectBullet2: "Credenciales en el llavero del sistema",
    connectBullet3: "MPL-2.0, un solo repositorio y versiones en GitHub",
    connectSignIn: "Leer la guía de inicio de sesión",
    connectPrivacy: "Notas de privacidad",
    providersLabel: "Servicios",
    providersHeading: "Dos servicios por ahora.",
    providers: [
      {
        title: "Slack",
        text: "Inicia sesión con tu propia sesión web. Slack no crea Parla ni le da soporte.",
        linkText: "Guía de inicio de sesión",
      },
      {
        title: "Parla Server",
        text: "Un servidor de chat que alojas tú. Inicias sesión en las páginas de tu servidor.",
        linkText: "Alojamiento propio",
      },
    ],
  },
  marketing: {
    features: {
      title: "Funciones | Parla",
      description:
        "Lo que hace Parla hoy: mensajes, búsqueda, caché sin conexión, notificaciones, llamadas, temas y herramientas de IA locales.",
      label: "Funciones",
      heading: "Lo que Parla hace hoy.",
      lede: "La aplicación de escritorio. Cada tarjeta enlaza a la página de la documentación que lo explica.",
      sections: [
        {
          heading: "Mensajes",
          items: [
            {
              title: "Hilos y reacciones",
              text: "Responde en un hilo, reacciona, menciona a personas y reenvía mensajes.",
              linkText: "Mensajes",
            },
            {
              title: "Búsqueda",
              text: "Busca en los mensajes guardados en tu ordenador y después en el servicio, con filtros como in:, from: y has:.",
              linkText: "Búsqueda",
            },
            {
              title: "Enviar más tarde y recordatorios",
              text: "Programa un mensaje y pon recordatorios sobre mensajes.",
              linkText: "Programados y recordatorios",
            },
            {
              title: "Archivos y vistas previas",
              text: "Las imágenes y los vídeos se ven en el sitio, y los clips se abren en la aplicación.",
              linkText: "Archivos y clips",
            },
          ],
        },
        {
          heading: "Uso diario",
          items: [
            {
              title: "Varios espacios",
              text: "Todos los espacios con sesión iniciada siguen conectados, con su propio contador y una lista conjunta de no leídos.",
              linkText: "Espacios",
            },
            {
              title: "Funciona sin conexión",
              text: "Los mensajes se guardan cifrados en tu ordenador. Los borradores se conservan y lo que envías sin conexión espera en una bandeja de salida.",
              linkText: "Sin conexión y caché",
            },
            {
              title: "Notificaciones tranquilas",
              text: "Pausa todo, elige un nivel por conversación y deja en silencio los chats silenciados.",
              linkText: "Notificaciones",
            },
            {
              title: "Primero el teclado",
              text: "Cambio rápido, paleta de comandos y un mapa de teclas en JSON con nombres de acción estables.",
              linkText: "Mapa de teclas",
            },
            {
              title: "Temas",
              text: "Temas en JSON que se recargan al editarlos. Cambia un color o toda la paleta.",
              linkText: "Apariencia",
            },
          ],
        },
        {
          heading: "Llamadas e IA",
          items: [
            {
              title: "Llamadas en directo",
              text: "Las llamadas en directo aparecen en la barra lateral y en una barra de llamada. Una llamada entrante suena, con entrar y rechazar.",
              linkText: "Llamadas",
            },
            {
              title: "IA, cuando la activas",
              text: "Ponte al día, resúmenes y preguntas usan un modelo de tu ordenador, o un proveedor en la nube si lo autorizas. Parla no ofrece ningún servicio de IA.",
              linkText: "IA",
            },
            {
              title: "Servidor MCP local",
              text: "Desactivado de serie y solo local. Las herramientas de IA de tu ordenador pueden leer tus sesiones y escribir cuando lo confirmas.",
              linkText: "IA y MCP",
            },
          ],
        },
      ],
    },
    apps: {
      title: "Aplicaciones | Parla",
      description:
        "Dónde funciona Parla hoy: versiones para macOS, Windows y Linux, una aplicación web en vista previa para Parla Server y aplicaciones móviles en desarrollo inicial.",
      label: "Aplicaciones",
      heading: "Dónde funciona Parla.",
      lede: "Las aplicaciones de escritorio están publicadas. La aplicación web es una vista previa. Las de móvil no están publicadas.",
      sections: [
        {
          heading: "Escritorio",
          items: [
            {
              title: "macOS",
              text: "macOS 14 o posterior, Apple silicon e Intel. Las compilaciones están autofirmadas.",
              linkText: "Descargar",
            },
            {
              title: "Windows",
              text: "Un instalador setup.exe para x64 y ARM64. Sin firma, así que SmartScreen avisa la primera vez.",
              linkText: "Descargar",
            },
            {
              title: "Linux",
              text: "Un paquete .deb y un AppImage para x86_64 y arm64. Sin firma.",
              linkText: "Descargar",
            },
          ],
        },
        {
          heading: "Navegador",
          items: [
            {
              title: "Aplicación web (vista previa)",
              text: "La sirve un Parla Server que gestionas tú o tu organización. Inicia sesión, lee canales, envía mensajes y busca.",
              linkText: "Documentación web",
            },
          ],
        },
        {
          heading: "Móviles, sin publicar",
          items: [
            {
              title: "iOS",
              text: "No está en App Store ni en TestFlight. La aplicación está en desarrollo inicial y se compila desde el código.",
              linkText: "Documentación de iOS",
            },
            {
              title: "Android",
              text: "No está en Google Play y las versiones no llevan APK. La aplicación está en desarrollo inicial y se compila desde el código.",
              linkText: "Documentación de Android",
            },
          ],
        },
      ],
    },
    plugins: {
      title: "Plugins | Parla",
      description:
        "Plugins oficiales de Parla para GIF, vistas previas de enlaces y pizarras, cómo funciona el aislamiento y cómo escribir el tuyo.",
      label: "Plugins",
      heading: "Añade lo que necesites.",
      lede: "Los plugins se descargan aparte. Parla solo instala uno cuando lo pides.",
      sections: [
        {
          heading: "Plugins oficiales",
          items: [
            {
              title: "GIPHY y KLIPY",
              text: "Búsqueda de GIF en el editor de mensajes.",
              linkText: "Búsqueda de GIF",
            },
            {
              title: "GitHub",
              text: "Vistas previas de pull requests, incidencias, commits, archivos, ejecuciones de workflows y gists.",
              linkText: "Vistas de GitHub",
            },
            {
              title: "Linear",
              text: "Vistas previas de incidencias, proyectos y ciclos.",
              linkText: "Vistas de Linear",
            },
            {
              title: "Jira",
              text: "Vistas previas de incidencias de Jira Cloud, con comentarios, cambios de estado e incidencias nuevas.",
              linkText: "Vistas de Jira",
            },
            {
              title: "Notion",
              text: "Vistas previas de páginas y filas de bases de datos, con comentarios y filas nuevas.",
              linkText: "Vistas de Notion",
            },
            {
              title: "Excalidraw",
              text: "Tarjetas para enlaces de Excalidraw, pizarras dentro de Parla y el comando /excalidraw.",
              linkText: "Excalidraw",
            },
          ],
        },
        {
          heading: "Aislados",
          items: [
            {
              title: "WebAssembly con límites",
              text: "Cada plugin se ejecuta aislado, con un límite de memoria y de tiempo. Si falla, Parla sigue funcionando.",
              linkText: "Cómo funcionan",
            },
            {
              title: "Permisos que se entienden",
              text: "El diálogo de instalación enumera antes todos los permisos. Todavía no hay registro de terceros; puedes instalar un plugin desde un archivo.",
              linkText: "Instalar y gestionar",
            },
          ],
        },
        {
          heading: "Crea uno",
          items: [
            {
              title: "SDK de Rust",
              text: "La API y el SDK de plugins son Apache-2.0 OR MIT.",
              linkText: "Escribir plugins",
            },
          ],
        },
      ],
    },
    selfHost: {
      title: "Alojamiento propio | Parla",
      description:
        "Parla Server es un servidor de chat que gestionas tú, con las aplicaciones de Parla como clientes.",
      label: "Alojamiento propio",
      heading: "Gestiona tu propio servidor de chat.",
      lede: "Parla Server guarda espacios, canales, mensajes, archivos y llamadas en un solo proceso en tu máquina, con SQLite de serie o PostgreSQL. Su código está disponible bajo la Elastic License 2.0.",
      sections: [
        {
          heading: "Consíguelo",
          items: [
            {
              title: "Binarios de Linux",
              text: "Las versiones incluyen archivos para x86_64 y aarch64 con la aplicación web y la página de invitados de llamadas.",
              linkText: "Versiones del servidor",
            },
            {
              title: "Desde el código",
              text: "Compílalo con las herramientas de Rust.",
              linkText: "Guía de instalación",
            },
          ],
        },
        {
          heading: "Qué hace",
          items: [
            {
              title: "Chat de equipo",
              text: "Espacios, canales, mensajes directos, hilos, archivos y apps. La aplicación de escritorio se conecta a él.",
              linkText: "Documentación del servidor",
            },
            {
              title: "Inicio de sesión",
              text: "Contraseñas con segundo factor y claves de acceso (passkeys).",
              linkText: "Inicio de sesión",
            },
            {
              title: "Llamadas",
              text: "Un relé multimedia integrado con enlaces para invitados. Las llamadas por el relé van cifradas de extremo a extremo.",
              linkText: "Llamadas",
            },
            {
              title: "Almacenamiento",
              text: "PostgreSQL, almacenamiento de objetos para archivos y cifrado en reposo.",
              linkText: "Almacenamiento",
            },
            {
              title: "Importar y exportar",
              text: "Un formato de archivo y un importador para exportaciones de chat genéricas.",
              linkText: "Importar y exportar",
            },
          ],
        },
        {
          heading: "Protocolo abierto",
          items: [
            {
              title: "Escribe tu cliente o servidor",
              text: "El protocolo está publicado.",
              linkText: "Protocolo",
            },
          ],
        },
      ],
    },
  },
  changelog: {
    title: "Novedades | Parla",
    description:
      "Notas de cada versión publicada de Parla, tomadas de las versiones de GitHub.",
    heading: "Novedades de Parla.",
    notesNote:
      "Las notas de cada versión se publican en inglés en las versiones de GitHub.",
    empty: "Todavía no hay versiones",
    emptyText:
      "Aún no se ha publicado nada. Las versiones aparecerán aquí en cuanto salga la primera.",
    prerelease: "Versión preliminar",
    unreleased: {
      heading: "Sin publicar",
      badge: "Aún no publicado",
      version: "Versión propuesta {version}",
      note: "Estos cambios están en la rama principal y todavía no forman parte de ninguna versión. Pueden cambiar antes de que salga la siguiente.",
    },
    newer: "Más recientes",
    older: "Anteriores",
    dateLocale: "es-ES",
    latestHeading: "Últimas versiones",
    productDesktop: "Escritorio",
    productWeb: "Aplicación web",
    productServer: "Servidor",
  },
  downloads: {
    title: "Descargas | Parla",
    description:
      "Descarga Parla para macOS, Windows o Linux, o compílalo desde el código fuente.",
    heading: "Descargas",
    lede: "Descarga Parla para macOS, Windows o Linux, o compílalo desde el código fuente.",
    macTitle: "macOS",
    downloadMac: "Descargar para macOS",
    downloadMacArm: "Descargar para Apple silicon",
    downloadMacIntel: "Descargar para Intel",
    downloadMacUniversal: "Descargar universal",
    macArchHint:
      "Apple silicon es cualquier Mac con chip de la serie M; mira menú Apple, Acerca de este Mac. La versión universal funciona en ambos.",
    macRequirements: "macOS 14 o posterior, Apple silicon e Intel",
    latest: "Última",
    signed: "Autofirmada",
    shaLabel: "SHA-256",
    copy: "Copiar",
    copied: "Copiado",
    checksumLink: "Suma de comprobación (SHA256SUMS)",
    attestationLabel: "Verificar la descarga",
    installTitle: "Instalar en macOS",
    installStep1: {
      title: "Abre el .dmg",
      text: "Arrastra Parla a Aplicaciones.",
    },
    installStep2: {
      title: "Abre Parla",
      text: "Comprueba las actualizaciones por su cuenta; puedes desactivarlo en los ajustes.",
    },
    installStep3: {
      title: "Permite el primer arranque",
      text: "macOS lo bloquea una vez. En macOS 15 o posterior, usa Ajustes del Sistema, Privacidad y seguridad, Abrir de todos modos. En macOS 14, haz Control-clic en Parla y elige Abrir.",
    },
    installStep4: {
      title: "Inicia sesión",
      text: "Lee antes la guía de inicio de sesión: Parla usa tu propia sesión web.",
    },
    installLink: "Guía de instalación",
    otherPlatformsTitle: "Windows y Linux",
    windowsTitle: "Windows",
    windowsRequirements: "x64 y ARM64",
    windowsHint:
      "El instalador no tiene firma de código, así que Windows SmartScreen avisa en la primera ejecución: pulsa Más información y después Ejecutar de todas formas.",
    linuxTitle: "Linux",
    linuxRequirements: "glibc 2.39 o posterior, x86_64 y arm64",
    linuxHint:
      "Usa el .deb en Debian y Ubuntu y el AppImage en el resto. Estas compilaciones no tienen firma de código.",
    unsigned: "Sin firma de código",
    packageLabels: {
      windowsX64: "Windows (x64)",
      windowsArm64: "Windows (ARM64)",
      debX64: "Linux .deb (x86_64)",
      debArm64: "Linux .deb (arm64)",
      appImageX64: "Linux AppImage (x86_64)",
      appImageArm64: "Linux AppImage (arm64)",
    },
    noRelease: "Todavía no hay ninguna versión",
    noReleaseText: "Aún no hay ninguna versión publicada para descargar.",
    releasesLink: "Versiones en GitHub",
    buildTitle: "Compilar desde el código fuente",
    buildText:
      "Puedes compilar y ejecutar Parla tú mismo con mise y la cadena de herramientas de Rust.",
    buildLink: "Guía de instalación",
    whatsNew: "Novedades de {version}",
    notesText:
      "Las notas de la versión vienen de las versiones de GitHub, en inglés.",
    fullChangelog: "Novedades completas",
    olderTitle: "Versiones anteriores",
    tableVersion: "Versión",
    tableDate: "Fecha",
    tableDownload: "Descarga",
    tableChecksum: "Suma de comprobación",
    allReleases: "Todas las versiones en GitHub",
    betaTitle: "Beta",
    betaText:
      "Las betas se compilan con cada cambio fusionado en main y se publican como versiones preliminares de GitHub. Pueden fallar y solo se conservan las últimas. Parla las ofrece dentro de la app solo si eliges el canal de actualizaciones Beta.",
    betaLatest: "Última beta: {version}",
    betaNone: "Ahora mismo no hay ninguna beta publicada.",
    betaReleasesLink: "Versiones beta en GitHub",
    betaDocsLink: "Cómo unirte al canal beta",
    betaOthersTitle: "Otros componentes",
    betaOthersText:
      "Las betas del servidor, de la app web, de Android y de los plugins también son versiones preliminares de GitHub, y se compilan solo cuando ese componente cambió. Las betas de plugins no están en el índice de plugins: instálalas a mano desde la versión preliminar.",
    betaOthersOpen: "Versión preliminar",
    betaComponentNames: {
      server: "Servidor",
      web: "App web",
      android: "Android",
      linear: "Plugin de Linear",
      notion: "Plugin de Notion",
      github: "Plugin de GitHub",
      giphy: "Plugin de GIPHY",
      klipy: "Plugin de KLIPY",
    },
    betaMobileText:
      "Las betas de Android también van a la pista beta de Play. Las de iOS van solo a TestFlight.",
    mobileTitle: "Móviles",
    mobileText:
      "Las aplicaciones de iOS y Android no están publicadas: no están en ninguna tienda ni hay paquete instalable. Puedes compilarlas desde el código.",
    mobileLink: "Documentación móvil",
    serverWebTitle: "Servidor y aplicación web",
    serverText:
      "Las versiones de Parla Server incluyen archivos de Linux para x86_64 y aarch64, con la aplicación web incorporada.",
    serverLink: "Versiones del servidor",
    webText:
      "La aplicación web también se publica por separado, como archivo para incorporar a un servidor.",
    webLink: "Versiones de la aplicación web",
  },
  notFound: {
    title: "Página no encontrada | Parla",
    description:
      "Esta página no existe. Vuelve a la página de inicio de Parla o a la documentación.",
    heading: "Página no encontrada",
    text: "La página que buscas no existe o ha cambiado de sitio.",
    home: "Volver al inicio",
  },
  docsVersions: {
    label: "Versión de la documentación",
    search: "Buscar versiones",
    noMatch: "Ninguna versión coincide",
    latest: "última",
    unreleased: "Sin publicar",
    searching: "Buscando en {version}",
    oldText: "Esta documentación es de {section} {version}.",
    oldLink: "Ver la última versión.",
    nextText: "Esta documentación describe cambios de {section} sin publicar.",
    nextLink: "Ver la última versión publicada.",
  },
  starsLabel: "GitHub, {count} estrellas",
  // Fumadocs UI keys are the English text followed by its "(note)" suffixes.
  translations: {
    "Choose a language(language switcher)": "Elige un idioma",
    "Choose a language(language switcher)(aria-label)": "Elige un idioma",
    "Search(search dialog)": "Buscar",
    "Search(search trigger)": "Buscar",
    "Open Search(search trigger)(aria-label)": "Abrir búsqueda",
    "Close Search(search dialog)(aria-label)": "Cerrar búsqueda",
    "On this page(table of contents)": "En esta página",
    "No Headings(table of contents)": "Sin encabezados",
    "Next Page(pagination)": "Página siguiente",
    "Previous Page(pagination)": "Página anterior",
    "Toggle Menu(mobile menu)(aria-label)": "Alternar menú",
    "Toggle Theme(theme switcher)(aria-label)": "Cambiar tema",
    "Light(theme switcher)(aria-label)": "Claro",
    "Dark(theme switcher)(aria-label)": "Oscuro",
    "System(theme switcher)(aria-label)": "Sistema",
    "Open Sidebar(sidebar)(aria-label)": "Abrir barra lateral",
    "Close Sidebar(sidebar)(aria-label)": "Cerrar barra lateral",
    "Collapse Sidebar(sidebar)(aria-label)": "Contraer barra lateral",
    "Skip to Content(skip link)": "Saltar al contenido",
    "Copy Text(code block)(aria-label)": "Copiar texto",
    "Copied Text(code block)(aria-label)": "Texto copiado",
  },
};
