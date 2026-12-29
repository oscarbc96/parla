import type { Marketing } from "@/i18n/ui";

export const ca: Marketing = {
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
            text: "Les imatges es veuen al mateix lloc, i a macOS els clips es reprodueixen a l'aplicació.",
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
            text: "Atura les notificacions d'un espai, tria un nivell per conversa i silencia xats perquè només avisin les mencions directes.",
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
            text: "Desactivat de sèrie i només local. Les eines d'IA del teu ordinador poden llegir els espais que comparteixis i, si ho permets, escriure-hi, amb la teva confirmació per defecte.",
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
            text: "Targetes per a enllaços d'Excalidraw, pissarres dins de Parla a macOS i l'ordre /excalidraw.",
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
            text: "PostgreSQL, emmagatzematge d'objectes per als fitxers i xifratge en repòs opcional de fitxers i secrets.",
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
};
