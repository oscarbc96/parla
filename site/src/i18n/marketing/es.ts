import type { Marketing } from "@/i18n/ui";

export const es: Marketing = {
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
            text: "Las imágenes se ven en el sitio, y en macOS los clips se reproducen en la aplicación.",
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
            text: "Pausa las notificaciones de un espacio, elige un nivel por conversación y silencia chats para que solo avisen las menciones directas.",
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
            text: "Desactivado de serie y solo local. Las herramientas de IA de tu ordenador pueden leer los espacios que compartas y, si lo permites, escribir, con tu confirmación por defecto.",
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
            text: "Tarjetas para enlaces de Excalidraw, pizarras dentro de Parla en macOS y el comando /excalidraw.",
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
            text: "PostgreSQL, almacenamiento de objetos para archivos y cifrado en reposo opcional de archivos y secretos.",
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
};
