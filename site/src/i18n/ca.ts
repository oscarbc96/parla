import type { Ui } from "@/i18n/ui";

export const ca: Ui = {
  nav: {
    main: "Principal",
    docs: "Documentació",
    changelog: "Novetats",
    download: "Baixades",
    github: "GitHub",
    openMenu: "Obre el menú",
    closeMenu: "Tanca el menú",
    product: "Producte",
    more: "Més",
    getParla: "Aconsegueix Parla",
    getParlaIphone: "Aconsegueix Parla per a iPhone",
    getParlaAndroid: "Aconsegueix Parla per a Android",
    starGithub: "Dona'ns una estrella a GitHub",
    downloadButton: "Baixa",
    features: "Funcions",
    apps: "Aplicacions",
    providers: "Serveis",
    plugins: "Connectors",
    selfHost: "Allotjament propi",
  },
  footer: {
    license: "Parla és codi obert sota la MPL-2.0.",
    source: "Codi a GitHub",
    privacy: "Privadesa",
    codeSigning: "Política de signatura de codi",
    llms: "llms.txt",
    colophon: "Aquest lloc està fet amb Astro i Fumadocs.",
  },
  docsTitle: "Documentació",
  language: "Llengua",
  home: {
    title: "Parla: un client de xat d'escriptori natiu i ràpid",
    description:
      "Client de xat d'escriptori lliure i de codi obert que funciona amb Slack i amb Parla Server. Poca memòria, diversos espais, teclat primer i servidor MCP local.",
    kicker: "Xat d'escriptori de codi obert",
    heading: "El xat del teu equip.",
    headingAccent: "Slack o el teu servidor.",
    lede: "Parla és un client d'escriptori natiu i ràpid, escrit en Rust i dibuixat de manera nativa, sense webview resident ni entorn d'execució de JavaScript. Funciona amb Slack i amb Parla Server, que pots allotjar tu. Tots els espais continuen amb la sessió iniciada i tot es fa amb el teclat.",
    docsButton: "Documentació",
    sourceButton: "Codi a GitHub",
    status: "En desenvolupament",
    statusText: "Compilacions per a macOS, Windows i Linux a GitHub Releases.",
    statusLink: "Compila'l des del codi font",
    platform:
      "macOS 14 o posterior (Apple silicon i Intel), Windows (x64 i ARM64) i Linux (x86_64 i arm64).",
    heroCaption:
      "Un fil obert al costat de la seva conversa, amb la barra lateral a l'esquerra.",
    featuresLabel: "Què es proposa Parla",
    featuresHeading: "Fet per a qui viu al xat.",
    features: [
      {
        title: "Velocitat nativa",
        text: "GPUI dibuixa a la GPU. Els missatges, el canvi de conversa i la cerca no esperen cap motor de navegador.",
        linkText: "Instal·la Parla",
      },
      {
        title: "Poca memòria",
        text: "Un procés, un fil d'interfície i una memòria cau local xifrada amb la mida que triïs.",
        linkText: "Sense connexió i memòria cau",
      },
      {
        title: "Diversos espais de treball",
        text: "Tots els espais continuen amb la sessió iniciada alhora, amb un selector, insígnies per espai i una única vista de no llegits.",
        linkText: "Espais i barra lateral",
      },
      {
        title: "Pensat per al teclat",
        text: "Selector ràpid, paleta d'ordres, salt al següent no llegit i un mapa de tecles en JSONC on cada acció té un nom estable.",
        linkText: "Ajustos i mapa de tecles",
      },
      {
        title: "Trucades en directe",
        text: "Les trucades actives surten a la barra lateral i en una barra de trucada. Una trucada entrant sona i es pot acceptar o rebutjar.",
        linkText: "Trucades al xat",
      },
      {
        title: "Fitxers i vistes prèvies",
        text: "Les imatges i el vídeo es previsualitzen al xat, els PDF mostren la imatge de vista prèvia que aporta el servei, els enviaments admeten fitxers de fins a 1 GB i els clips s'obren a l'app.",
        linkText: "Fitxers i clips",
      },
      {
        title: "Notificacions discretes",
        text: "Pausa-ho tot, tria un nivell per conversa i mantén en silenci els xats silenciats. La notificació diu qui i on.",
        linkText: "Regles de notificació",
      },
      {
        title: "Servidor MCP local",
        text: "Els agents d'IA de la mateixa màquina llegeixen les teves sessions i escriuen només amb confirmació. Desactivat per defecte i només local.",
      },
      {
        title: "Codi obert",
        text: "MPL-2.0, un únic repositori. Les compilacions per a macOS, Windows i Linux són a GitHub Releases. L'SDK de connectors és Apache-2.0 OR MIT.",
        linkText: "Llegeix el codi",
      },
    ],
    downloadHeading: "Prova Parla al teu ordinador.",
    downloadText:
      "Hi ha compilacions per a macOS, Windows i Linux a GitHub Releases. També el pots compilar des del codi font.",
    themesLabel: "Fes-lo teu",
    themesTitle: "Els teus colors, en un fitxer que pots compartir.",
    themesTextBefore:
      "Els temes són fitxers JSON amb la mateixa forma general que els temes de Zed. Deixa'n un a ",
    themesTextAfter:
      " i es recarrega en calent. Canvia un sol token o tota la paleta i envia el fitxer al teu equip.",
    themesLight: "Parla Light",
    themesDark: "Parla Dark",
    themesDefault: "Predeterminat",
    themesPresets: "Accents predefinits",
    themesFile: "themes/priya.json",
    themesLink: "Aparença a la documentació",
    extLabel: "Amplia'l",
    extTitle: "Amplia'l sense lliurar la teva sessió.",
    extText:
      "Els connectors s'executen com a WebAssembly en un entorn aïllat amb els permisos que declaren i mai veuen el token de la teva sessió. Un servidor MCP local permet que els agents d'IA d'aquest equip llegeixin, i escriguin només després que ho confirmis.",
    extPluginsTitle: "Connectors",
    extPluginsText:
      "Els connectors oficials afegeixen cerca de GIF, previsualitzacions d'enllaços de GitHub, Linear, Jira i Notion, i pissarres d'Excalidraw. Instal·la'ls des de la configuració. SDK sota Apache-2.0 OR MIT.",
    extMcpTitle: "Servidor MCP local",
    extMcpText:
      "Desactivat per defecte i només local. Cada escriptura es confirma per defecte i queda registrada en un registre d'auditoria.",
    extKeymapTitle: "Mapa de tecles",
    extKeymapText:
      "Un mapa de tecles JSONC on cada acció té un nom estable, perquè connectors i persones assignin el mateix.",
    buildButton: "Compilar des del codi font",
    releasesButton: "Versions a GitHub",
    changelogButton: "Novetats",
    allDownloads: "Totes les opcions de baixada",
    heroAlt:
      "Un fil obert al costat de la seva conversa a Parla: el missatge original i dues respostes, amb la barra lateral a l'esquerra.",
    galleryLabel: "Parla d'un cop d'ull",
    gallery: [
      {
        shot: "search",
        title: "Cerca que es queda a la conversa",
        text: "Prem cmd-shift-f per cercar als missatges desats en aquest dispositiu i després al proveïdor. Filtres com in:, from: i has: funcionen com a paraules.",
        alt: "El panell de cerca al costat d'una conversa: resultats de 'cache' amb les paraules coincidents ressaltades.",
      },
      {
        shot: "switcher",
        title: "Salta a qualsevol lloc amb el teclat",
        text: "El selector ràpid troba una conversa de qualsevol espai de treball amb sessió iniciada mentre escrius.",
        alt: "El selector ràpid obert sobre una conversa, amb els canals que coincideixen amb 'gen' en dos espais de treball.",
      },
      {
        shot: "live-call",
        title: "Trucades en directe d'un cop d'ull",
        text: "Un punt verd a la barra lateral, una barra amb qui hi participa i un botó Uneix-te, i targetes a la conversa.",
        alt: "Una conversa amb una trucada en curs: un punt verd a la barra lateral, una barra amb les persones que hi participen i un botó Uneix-te, i targetes de trucada a la conversa.",
      },
    ],
    connectLabel: "Com es connecta",
    connectHeading: "Directe al servei que fas servir.",
    connectText:
      "Amb Slack, Parla inicia la sessió amb el token i la galeta de la teva sessió web i parla directament amb Slack. No cal crear cap app de Slack i el projecte no té cap servidor. És un mètode no oficial amb riscos reals, així que llegeix abans la guia d'inici de sessió. Amb Parla Server, Parla parla amb el servidor que gestiones tu o la teva organització.",
    connectBullet1:
      "Magatzem local xifrat i una memòria cau amb la mida que triïs",
    connectBullet2: "Credencials al clauer del sistema",
    connectBullet3: "MPL-2.0, un sol repositori i versions a GitHub",
    connectSignIn: "Llegeix la guia d'inici de sessió",
    connectPrivacy: "Notes de privadesa",
    providersLabel: "Serveis",
    providersHeading: "Dos serveis ara mateix.",
    providers: [
      {
        title: "Slack",
        text: "Inicia la sessió amb la teva sessió web. Slack no fa Parla ni li dona suport.",
        linkText: "Guia d'inici de sessió",
      },
      {
        title: "Parla Server",
        text: "Un servidor de xat que allotges tu. Inicies la sessió a les pàgines del teu servidor.",
        linkText: "Allotjament propi",
      },
    ],
  },
  marketing: {
    features: {
      title: "Funcions | Parla",
      description:
        "Què fa Parla avui: missatges, cerca, memòria cau sense connexió, notificacions, trucades, temes i eines d'IA locals.",
      label: "Funcions",
      heading: "Què fa Parla avui.",
      lede: "L'aplicació d'escriptori. Cada targeta enllaça amb la pàgina de la documentació que ho explica.",
      sections: [
        {
          heading: "Missatges",
          items: [
            {
              title: "Fils i reaccions",
              text: "Respon en un fil, reacciona, menciona persones i reenvia missatges.",
              linkText: "Missatges",
            },
            {
              title: "Cerca",
              text: "Cerca als missatges desats al teu ordinador i després al servei, amb filtres com in:, from: i has:.",
              linkText: "Cerca",
            },
            {
              title: "Envia més tard i recordatoris",
              text: "Programa un missatge i posa recordatoris sobre missatges.",
              linkText: "Programats i recordatoris",
            },
            {
              title: "Fitxers i previsualitzacions",
              text: "Les imatges i els vídeos es veuen al mateix lloc, i els clips s'obren a l'aplicació.",
              linkText: "Fitxers i clips",
            },
          ],
        },
        {
          heading: "Ús diari",
          items: [
            {
              title: "Diversos espais",
              text: "Tots els espais amb la sessió iniciada continuen connectats, amb el seu comptador i una llista conjunta de no llegits.",
              linkText: "Espais",
            },
            {
              title: "Funciona sense connexió",
              text: "Els missatges es desen xifrats al teu ordinador. Els esborranys es conserven i el que envies sense connexió espera a la safata de sortida.",
              linkText: "Sense connexió i memòria cau",
            },
            {
              title: "Notificacions tranquil·les",
              text: "Atura-ho tot, tria un nivell per conversa i deixa en silenci els xats silenciats.",
              linkText: "Notificacions",
            },
            {
              title: "Primer el teclat",
              text: "Canvi ràpid, paleta d'ordres i un mapa de tecles en JSON amb noms d'acció estables.",
              linkText: "Mapa de tecles",
            },
            {
              title: "Temes",
              text: "Temes en JSON que es recarreguen mentre els edites. Canvia un color o tota la paleta.",
              linkText: "Aparença",
            },
          ],
        },
        {
          heading: "Trucades i IA",
          items: [
            {
              title: "Trucades en directe",
              text: "Les trucades en directe apareixen a la barra lateral i en una barra de trucada. Una trucada entrant sona, amb entrar i rebutjar.",
              linkText: "Trucades",
            },
            {
              title: "IA, quan l'actives",
              text: "Posa't al dia, resums i preguntes fan servir un model del teu ordinador, o un proveïdor al núvol si ho autoritzes. Parla no ofereix cap servei d'IA.",
              linkText: "IA",
            },
            {
              title: "Servidor MCP local",
              text: "Desactivat de sèrie i només local. Les eines d'IA del teu ordinador poden llegir les teves sessions i escriure quan ho confirmes.",
              linkText: "IA i MCP",
            },
          ],
        },
      ],
    },
    apps: {
      title: "Aplicacions | Parla",
      description:
        "On funciona Parla avui: versions per a macOS, Windows i Linux, una aplicació web en previsualització per a Parla Server i apps mòbils en desenvolupament inicial.",
      label: "Aplicacions",
      heading: "On funciona Parla.",
      lede: "Les aplicacions d'escriptori estan publicades. L'aplicació web és una previsualització. Les de mòbil no estan publicades.",
      sections: [
        {
          heading: "Escriptori",
          items: [
            {
              title: "macOS",
              text: "macOS 14 o posterior, Apple silicon i Intel. Les compilacions estan autosignades.",
              linkText: "Baixa",
            },
            {
              title: "Windows",
              text: "Un instal·lador setup.exe per a x64 i ARM64. Sense signar, així que SmartScreen avisa el primer cop.",
              linkText: "Baixa",
            },
            {
              title: "Linux",
              text: "Un paquet .deb i un AppImage per a x86_64 i arm64. Sense signar.",
              linkText: "Baixa",
            },
          ],
        },
        {
          heading: "Navegador",
          items: [
            {
              title: "Aplicació web (previsualització)",
              text: "La serveix un Parla Server que gestiones tu o la teva organització. Inicia la sessió, llegeix canals, envia missatges i cerca.",
              linkText: "Documentació web",
            },
          ],
        },
        {
          heading: "Mòbils, sense publicar",
          items: [
            {
              title: "iOS",
              text: "No és a l'App Store ni a TestFlight. L'aplicació està en desenvolupament inicial i es compila des del codi.",
              linkText: "Documentació d'iOS",
            },
            {
              title: "Android",
              text: "No és a Google Play i les versions no porten APK. L'aplicació està en desenvolupament inicial i es compila des del codi.",
              linkText: "Documentació d'Android",
            },
          ],
        },
      ],
    },
    plugins: {
      title: "Connectors del client | Parla",
      description:
        "Connectors oficials de Parla per a GIF, previsualitzacions d'enllaços i pissarres, com funciona l'aïllament i com escriure'n un.",
      label: "Connectors",
      heading: "Afegeix el que necessitis.",
      lede: "Els connectors es baixen a part. Parla només n'instal·la un quan l'hi demanes.",
      sections: [
        {
          heading: "Connectors oficials",
          items: [
            {
              title: "GIPHY i KLIPY",
              text: "Cerca de GIF a l'editor de missatges.",
              linkText: "Cerca de GIF",
            },
            {
              title: "GitHub",
              text: "Previsualitzacions de pull requests, incidències, commits, fitxers, execucions de workflows i gists.",
              linkText: "Vistes de GitHub",
            },
            {
              title: "Linear",
              text: "Previsualitzacions d'incidències, projectes i cicles.",
              linkText: "Vistes de Linear",
            },
            {
              title: "Jira",
              text: "Previsualitzacions d'incidències de Jira Cloud, amb comentaris, canvis d'estat i incidències noves.",
              linkText: "Vistes de Jira",
            },
            {
              title: "Notion",
              text: "Previsualitzacions de pàgines i files de bases de dades, amb comentaris i files noves.",
              linkText: "Vistes de Notion",
            },
            {
              title: "Excalidraw",
              text: "Targetes per a enllaços d'Excalidraw, pissarres dins de Parla i l'ordre /excalidraw.",
              linkText: "Excalidraw",
            },
          ],
        },
        {
          heading: "Aïllats",
          items: [
            {
              title: "WebAssembly amb límits",
              text: "Cada connector s'executa aïllat, amb un límit de memòria i de temps. Si falla, Parla continua funcionant.",
              linkText: "Com funcionen",
            },
            {
              title: "Permisos que s'entenen",
              text: "El diàleg d'instal·lació enumera abans tots els permisos. Encara no hi ha cap registre de tercers; pots instal·lar un connector des d'un fitxer.",
              linkText: "Instal·la i gestiona",
            },
          ],
        },
        {
          heading: "Fes-ne un",
          items: [
            {
              title: "SDK de Rust",
              text: "L'API i l'SDK de connectors són Apache-2.0 OR MIT.",
              linkText: "Escriure connectors",
            },
          ],
        },
      ],
    },
    selfHost: {
      title: "Allotjament propi | Parla",
      description:
        "Parla Server és un servidor de xat que gestiones tu, amb les aplicacions de Parla com a clients.",
      label: "Allotjament propi",
      heading: "Gestiona el teu servidor de xat.",
      lede: "Parla Server desa espais, canals, missatges, fitxers i trucades en un sol procés a la teva màquina, amb SQLite de sèrie o PostgreSQL. El codi està disponible sota l'Elastic License 2.0.",
      sections: [
        {
          heading: "Aconsegueix-lo",
          items: [
            {
              title: "Binaris de Linux",
              text: "Les versions inclouen arxius per a x86_64 i aarch64 amb l'aplicació web i la pàgina de convidats de les trucades.",
              linkText: "Versions del servidor",
            },
            {
              title: "Des del codi",
              text: "Compila'l amb les eines de Rust.",
              linkText: "Guia d'instal·lació",
            },
          ],
        },
        {
          heading: "Què fa",
          items: [
            {
              title: "Xat d'equip",
              text: "Espais, canals, missatges directes, fils, fitxers i apps. L'aplicació d'escriptori s'hi connecta.",
              linkText: "Documentació del servidor",
            },
            {
              title: "Inici de sessió",
              text: "Contrasenyes amb segon factor i claus d'accés (passkeys).",
              linkText: "Inici de sessió",
            },
            {
              title: "Trucades",
              text: "Un relé multimèdia integrat amb enllaços per a convidats. Les trucades pel relé van xifrades d'extrem a extrem.",
              linkText: "Trucades",
            },
            {
              title: "Emmagatzematge",
              text: "PostgreSQL, emmagatzematge d'objectes per als fitxers i xifratge en repòs.",
              linkText: "Emmagatzematge",
            },
            {
              title: "Importa i exporta",
              text: "Un format d'arxiu i un importador per a exportacions de xat genèriques.",
              linkText: "Importa i exporta",
            },
          ],
        },
        {
          heading: "Protocol obert",
          items: [
            {
              title: "Escriu el teu client o servidor",
              text: "El protocol està publicat.",
              linkText: "Protocol",
            },
          ],
        },
      ],
    },
  },
  changelog: {
    title: "Novetats | Parla",
    description:
      "Notes de cada versió publicada de Parla, preses de les versions de GitHub.",
    heading: "Novetats de Parla.",
    notesNote:
      "Les notes de cada versió es publiquen en anglès a les versions de GitHub.",
    empty: "Encara no hi ha versions",
    emptyText:
      "Encara no s'ha publicat res. Les versions apareixeran aquí tan bon punt surti la primera.",
    prerelease: "Versió preliminar",
    unreleased: {
      heading: "Sense publicar",
      badge: "Encara no publicat",
      version: "Versió proposada {version}",
      note: "Aquests canvis són a la branca principal i encara no formen part de cap versió. Poden canviar abans que surti la següent.",
    },
    newer: "Més recents",
    older: "Anteriors",
    dateLocale: "ca",
    latestHeading: "Últimes versions",
    productDesktop: "Escriptori",
    productWeb: "Aplicació web",
    productServer: "Servidor",
  },
  downloads: {
    title: "Baixades | Parla",
    description:
      "Baixa Parla per a macOS, Windows o Linux, o compila'l des del codi font.",
    heading: "Baixades",
    lede: "Baixa Parla per a macOS, Windows o Linux, o compila'l des del codi font.",
    macTitle: "macOS",
    downloadMac: "Baixa per a macOS",
    downloadMacArm: "Baixa per a Apple silicon",
    downloadMacIntel: "Baixa per a Intel",
    downloadMacUniversal: "Baixa la universal",
    macArchHint:
      "Apple silicon és qualsevol Mac amb xip de la sèrie M; mira menú Apple, Quant a aquest Mac. La versió universal funciona en tots dos.",
    macRequirements: "macOS 14 o posterior, Apple silicon i Intel",
    latest: "Última",
    signed: "Autosignada",
    shaLabel: "SHA-256",
    copy: "Copia",
    copied: "Copiat",
    checksumLink: "Suma de comprovació (SHA256SUMS)",
    attestationLabel: "Verifica la baixada",
    installTitle: "Instal·la a macOS",
    installStep1: {
      title: "Obre el .dmg",
      text: "Arrossega Parla a Aplicacions.",
    },
    installStep2: {
      title: "Obre Parla",
      text: "Comprova les actualitzacions pel seu compte; ho pots desactivar als ajustos.",
    },
    installStep3: {
      title: "Permet el primer arrencament",
      text: "macOS ho bloqueja una vegada. A macOS 15 o posterior, fes servir Configuració del Sistema, Privadesa i seguretat, Obre-ho igualment. A macOS 14, fes Control-clic a Parla i tria Obre.",
    },
    installStep4: {
      title: "Inicia sessió",
      text: "Llegeix abans la guia d'inici de sessió: Parla fa servir la teva pròpia sessió web.",
    },
    installLink: "Guia d'instal·lació",
    otherPlatformsTitle: "Windows i Linux",
    windowsTitle: "Windows",
    windowsRequirements: "x64 i ARM64",
    windowsHint:
      "L'instal·lador no té signatura de codi, així que Windows SmartScreen avisa en la primera execució: fes clic a Més informació i després a Executa igualment.",
    linuxTitle: "Linux",
    linuxRequirements: "glibc 2.39 o posterior, x86_64 i arm64",
    linuxHint:
      "Fes servir el .deb a Debian i Ubuntu i l'AppImage a la resta. Aquestes compilacions no tenen signatura de codi.",
    unsigned: "Sense signatura de codi",
    packageLabels: {
      windowsX64: "Windows (x64)",
      windowsArm64: "Windows (ARM64)",
      debX64: "Linux .deb (x86_64)",
      debArm64: "Linux .deb (arm64)",
      appImageX64: "Linux AppImage (x86_64)",
      appImageArm64: "Linux AppImage (arm64)",
    },
    noRelease: "Encara no hi ha cap versió",
    noReleaseText: "Encara no hi ha cap versió publicada per baixar.",
    releasesLink: "Versions a GitHub",
    buildTitle: "Compilar des del codi font",
    buildText:
      "Pots compilar i executar Parla tu mateix amb mise i la cadena d'eines de Rust.",
    buildLink: "Guia d'instal·lació",
    whatsNew: "Novetats de {version}",
    notesText:
      "Les notes de la versió venen de les versions de GitHub, en anglès.",
    fullChangelog: "Novetats completes",
    olderTitle: "Versions anteriors",
    tableVersion: "Versió",
    tableDate: "Data",
    tableDownload: "Baixada",
    tableChecksum: "Suma de comprovació",
    allReleases: "Totes les versions a GitHub",
    betaTitle: "Beta",
    betaText:
      "Les betes es compilen amb cada canvi fusionat a main i es publiquen com a versions preliminars de GitHub. Poden fallar i només es conserven les darreres. Parla les ofereix dins de l'app només si tries el canal d'actualitzacions Beta.",
    betaLatest: "Darrera beta: {version}",
    betaNone: "Ara mateix no hi ha cap beta publicada.",
    betaReleasesLink: "Versions beta a GitHub",
    betaDocsLink: "Com unir-te al canal beta",
    betaOthersTitle: "Altres components",
    betaOthersText:
      "Les betes del servidor, de l'app web, d'Android i dels plugins també són versions preliminars de GitHub, i es compilen només quan aquell component ha canviat. Les betes de plugins no són a l'índex de plugins: instal·la-les a mà des de la versió preliminar.",
    betaOthersOpen: "Versió preliminar",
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
      "Les betes d'Android també van a la pista beta de Play. Les d'iOS van només a TestFlight.",
    mobileTitle: "Mòbils",
    mobileText:
      "Les aplicacions d'iOS i Android no estan publicades: no són a cap botiga ni hi ha cap paquet instal·lable. Les pots compilar des del codi.",
    mobileLink: "Documentació mòbil",
    serverWebTitle: "Servidor i aplicació web",
    serverText:
      "Les versions de Parla Server inclouen arxius de Linux per a x86_64 i aarch64, amb l'aplicació web incorporada.",
    serverLink: "Versions del servidor",
    webText:
      "L'aplicació web també es publica a part, com a arxiu per incorporar a un servidor.",
    webLink: "Versions de l'aplicació web",
  },
  notFound: {
    title: "Pàgina no trobada | Parla",
    description:
      "Aquesta pàgina no existeix. Torna a la pàgina d'inici de Parla o a la documentació.",
    heading: "Pàgina no trobada",
    text: "La pàgina que cerques no existeix o ha canviat de lloc.",
    home: "Torna a l'inici",
  },
  docsVersions: {
    label: "Versió de la documentació",
    search: "Cerca versions",
    noMatch: "Cap versió coincideix",
    latest: "darrera",
    unreleased: "Sense publicar",
    searching: "Cercant a {version}",
    oldText: "Aquesta documentació és per a la versió {version} ({section}).",
    oldLink: "Veure la darrera versió.",
    nextText: "Aquesta documentació descriu canvis sense publicar ({section}).",
    nextLink: "Veure la darrera versió publicada.",
  },
  starsLabel: "GitHub, {count} estrelles",
  // Fumadocs UI keys are the English text followed by its "(note)" suffixes.
  translations: {
    "Choose a language(language switcher)": "Tria una llengua",
    "Choose a language(language switcher)(aria-label)": "Tria una llengua",
    "Search(search dialog)": "Cerca",
    "Search(search trigger)": "Cerca",
    "Open Search(search trigger)(aria-label)": "Obre la cerca",
    "Close Search(search dialog)(aria-label)": "Tanca la cerca",
    "On this page(table of contents)": "En aquesta pàgina",
    "No Headings(table of contents)": "Sense encapçalaments",
    "Next Page(pagination)": "Pàgina següent",
    "Previous Page(pagination)": "Pàgina anterior",
    "Toggle Menu(mobile menu)(aria-label)": "Mostra o amaga el menú",
    "Toggle Theme(theme switcher)(aria-label)": "Canvia el tema",
    "Light(theme switcher)(aria-label)": "Clar",
    "Dark(theme switcher)(aria-label)": "Fosc",
    "System(theme switcher)(aria-label)": "Sistema",
    "Open Sidebar(sidebar)(aria-label)": "Obre la barra lateral",
    "Close Sidebar(sidebar)(aria-label)": "Tanca la barra lateral",
    "Collapse Sidebar(sidebar)(aria-label)": "Plega la barra lateral",
    "Skip to Content(skip link)": "Salta al contingut",
    "Copy Text(code block)(aria-label)": "Copia el text",
    "Copied Text(code block)(aria-label)": "Text copiat",
  },
};
