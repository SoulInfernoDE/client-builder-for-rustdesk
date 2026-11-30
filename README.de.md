<p align="center">
  <img src="app/src-tauri/icons/icon.png" width="128" alt="Logo von Client Builder for RustDesk-based Apps">
</p>

<h1 align="center">Client Builder for RustDesk-based Apps</h1>

*[English version](README.md)*

> Steht in keiner Verbindung zu RustDesk oder Purslane Tech Pte. Ltd. und wird
> von dort weder unterstützt noch gesponsert. „RustDesk“ wird nur verwendet, um
> die Kompatibilität zu beschreiben, und ist möglicherweise eine Marke seines
> Inhabers.

Ein Open-Source-Werkzeug, das aus dem RustDesk-Quellcode (AGPL-3.0) einen
eigenen Fernwartungs-Client baut – vorkonfiguriert für deinen selbst
betriebenen RustDesk-Server, mit eigenem Namen und einem eigenen Schlüssel zum
Signieren der Konfiguration.

Es gibt eine kleine plattformübergreifende Desktop-App (Tauri) und ein
Kommandozeilenprogramm (`rdcb`).

| Server | Client | Ausgabe |
| --- | --- | --- |
| ![Reiter Server](docs/screenshots/de-server.png) | ![Reiter Client](docs/screenshots/de-client.png) | ![Reiter Ausgabe](docs/screenshots/de-output.png) |

## Funktionen

- **Server im Netz finden.** Durchsucht die lokalen Netze nach RustDesk-Servern
  (hbbs) und füllt die Client-Einstellungen vor, einschließlich des öffentlichen
  Servernamens, den der Server ankündigt.
- **Server prüfen.** Erreichbarkeit von Rendezvous (hbbs), Relay (hbbr),
  WebSocket und API, ob der Server einen Schlüssel verlangt und ob ein
  angegebener Schlüssel stimmt.
- **Konfiguration ohne Build.** Erzeugt den Konfigurations-String, den das
  *offizielle* RustDesk-Programm akzeptiert (`rustdesk --config <String>` oder
  ein umbenannter Windows-Installer `<Name>-licensed-<String>.exe`).
- **Eigenen Client aus dem Quellcode bauen.** Arbeitet Server, Schlüssel, API,
  Relay, Programmname und beliebige RustDesk-Optionen (Standard, erzwungen,
  eingebaut) in den RustDesk-Quellcode ein und baut installierbare Pakete –
  auf diesem Computer, per SSH auf einem Build-Host oder über
  GitHub-/Forgejo-Actions.
- **Eigener Name.** Mit einem Programmnamen wird der Client durchgängig
  umbenannt: Fenstertitel, Texte, Paket, Programm, Dienst und
  Einstellungsordner.
- **Quelltext-Archiv inklusive.** Jeder Build erzeugt zusätzlich den
  vollständigen gepatchten Quellcode, damit du beim Weitergeben des Clients
  die AGPL erfüllen kannst.
- **Eigener Signaturschlüssel.** Der gebaute Client vertraut *deinem* Schlüssel
  statt dem der RustDesk-Firma. So lassen sich später signierte
  `custom.txt`-Dateien verteilen, um die Konfiguration ohne neuen Build zu ändern.
- Oberfläche auf Englisch und Deutsch (Locale-Kataloge in `locales/`).

## Funktionsweise

RustDesk liest eine Client-Konfiguration aus einer signierten `custom.txt`
neben dem Programm. Offizielle Builds akzeptieren nur Dateien, die die
RustDesk-Firma signiert hat. Dieses Werkzeug baut deshalb einen eigenen
AGPL-Client, der deinem eigenen Signaturschlüssel vertraut. Es baut RustDesk
aus dem Quellcode und

1. setzt den einkompilierten Standardserver, Schlüssel, Ports und die API-URL,
2. ersetzt den Prüfschlüssel für `custom.txt` durch deinen Builder-Schlüssel und
3. bettet deine signierte Konfiguration ein, sodass der Client ohne
   zusätzliche Datei funktioniert. Werte aus einer gültigen `custom.txt` neben
   dem Programm überschreiben die eingebetteten; eine ungültige Datei wird
   ignoriert.

Jede Quellcode-Änderung ist eine verankerte Ersetzung, die genau einmal passen
muss. Ändert RustDesk den Code, bricht der Build mit einer klaren Meldung ab,
statt einen Client zu erzeugen, der seine Konfiguration stillschweigend ignoriert.

## Download

Installationspakete der Desktop-App (Linux `.deb`, `.rpm` und `.AppImage`,
Windows `.msi` und Setup-`.exe`, macOS `.dmg` für Intel-Macs) und das
Kommandozeilenprogramm `rdcb` hängen an den Releases dieses Repositorys. Die
Desktop-App enthält das Kommandozeilenprogramm. Die macOS-App ist ad hoc
signiert: beim ersten Mal per Rechtsklick > Öffnen starten.

## Schnellstart (Kommandozeile)

```sh
cargo build --release -p rdcb-cli
alias rdcb=target/release/rdcb

rdcb discover                       # lokale Netze durchsuchen
rdcb probe rd.example.org --key "$(cat id_ed25519.pub)"
rdcb config-string --host rd.example.org --key "…" --exe-name
rdcb keygen -o builder.key          # diese Datei geheim halten
rdcb build -p profile.json --key-file builder.key --ssh root@buildhost
```

Ein Profil ist eine JSON-Datei, siehe
[`examples/profile.example.json`](examples/profile.example.json). Angaben auf
der Kommandozeile überschreiben das Profil.

## Desktop-App

Die App liegt in `app/`. Die Oberfläche ist schlichtes HTML/CSS/JS (`app/ui`),
das Backend `app/src-tauri`, die gesamte Logik steckt in `crates/rdcb-core`.

```sh
cargo install tauri-cli --version "^2"
cd app/src-tauri
cargo tauri dev        # starten
cargo tauri build      # installierbare Pakete für die aktuelle Plattform
```

Die Build-Hooks kompilieren zuerst die `rdcb`-CLI (`scripts/prepare-sidecar.py`)
und packen sie mit in das App-Paket. Unter Linux werden die
WebKitGTK-Entwicklungspakete benötigt
(`libwebkit2gtk-4.1-dev libgtk-3-dev librsvg2-dev`).

## Build-Hosts

Der erste Build lädt und kompiliert viel (vcpkg-Bibliotheken, Rust-Toolchain,
Flutter-SDK) und dauert lange; spätere Builds nutzen den Cache im
Arbeitsverzeichnis (Standard `/opt/rdcb`).

| Ziel | Rezept | Build-Host |
| --- | --- | --- |
| Linux `.deb` (x86_64, Flutter-Oberfläche) | `builders/linux/build-deb.sh` | Ubuntu 22.04/24.04, root, ~40 GB Platte, 16 GB RAM empfohlen |
| Windows-Installer `.exe` und `.msi` (x64, Flutter-Oberfläche) | `builders/windows/build-exe.ps1` | Windows 10/11 x64, Administrator, ~60 GB Platte; installiert Visual Studio Build Tools, LLVM, Rust, Python und Git per winget |
| Android `.apk`, eine je Architektur: arm64, armv7, x86_64 (Flutter-Oberfläche) | `builders/android/build-apk.sh` | derselbe Linux-Build-Host wie für `.deb`, ~35 GB mehr Platte; lädt Android-SDK, -NDK und JDK; `RDCB_ANDROID_ABIS` (z. B. `arm64-v8a`) schränkt die Architekturen bei lokalen und CI-Builds ein |
| macOS `.dmg` (Architektur des Build-Hosts, Flutter-Oberfläche) | `builders/macos/build-dmg.sh` | macOS mit Xcode (Homebrew nur auf Apple Silicon), normaler Benutzer, ~60 GB Platte; die App wird ad hoc signiert (ohne Developer ID) |

Das Ziel wählst du mit `--target linux|windows|android|macos` (CLI) oder in
der App. Die Windows-Pakete enthalten die optionalen Upstream-Treiber für
virtuelle Bildschirme und Drucker, sofern deren Prüfsummen stimmen.
Die Android-App bekommt eine eigene Anwendungs-ID (Profilfeld `app-id`,
zugleich die macOS-Bundle-ID, Standard `com.<name>.client`) und wird mit dem
Android-Debug-Schlüssel des Build-Hosts signiert (`~/.android/debug.keystore`);
diese Datei aufbewahren, um Updates veröffentlichen zu können. Jeder
Build schreibt außerdem das Quelltext-Archiv des Clients
(`<Name>_<Version>_source.tar.gz` bzw. `.zip`).

Unter macOS registriert der Client ein eigenes URL-Schema (`<name>://`) und eine
eigene Bundle-ID. Bekannte Einschränkung: In Tests unter macOS 26 erreichte das
Fenster der ad hoc signierten App einen Rendezvous-Server im lokalen Netz auch
dann nicht, wenn der Zugriff auf „Lokales Netzwerk“ erlaubt war (ihr
Hintergrunddienst schon); Server im Internet sind nicht betroffen. Mit einer
Developer-ID-Signatur sollte das nicht auftreten. Jeder Download, aus dem ein
Rezept Werkzeuge installiert, wird gegen eine fest hinterlegte oder offiziell
veröffentlichte Prüfsumme geprüft.

Das Rezept liest die Werkzeugversionen (Rust, Flutter, vcpkg,
flutter_rust_bridge) aus den Workflows der jeweils gebauten RustDesk-Version
und folgt Upstream damit automatisch. Bitte eine eigene VM oder einen eigenen
Container verwenden: Das Rezept installiert Systempakete.

Um stattdessen auf GitHub Actions oder Forgejo Actions zu bauen, dient die
Workflow-Vorlage [`builders/ci/build-client.yml`](builders/ci/build-client.yml).

Für Builds per SSH braucht der Build-Host eine SSH-Anmeldung per Schlüssel
(unter Windows den OpenSSH-Server). Das Rezept läuft auf dem Build-Host
losgelöst, ein Verbindungsabbruch stoppt den Build also nicht: Der Builder
verbindet sich neu und zeigt das Log weiter an. Pro Arbeitsverzeichnis läuft
immer nur ein Build. Das Rezept braucht außerdem das Programm `rdcb` auf dem Build-Host; CLI und
App laden ihre eigene Kopie automatisch hoch (die App bringt sie mit). Das
klappt, wenn diese Binary für das System des Build-Hosts gebaut ist. Für ein
anderes System eine passende Binary mit `--upload-rdcb` mitgeben, `rdcb` dort
installieren (unter Windows wird es auch in `C:\rdcb\tools\bin` gefunden)
oder den Pfad mit `--rdcb-bin` angeben.

## Umbenennung

Mit einem Programmnamen (zum Beispiel `TestDesk`) wird der Client einheitlich
umbenannt. RustDesk leitet Paket, Programm, systemd-Dienst,
Einstellungsordner und URL-Schema zur Laufzeit aus dem Namen in
Kleinbuchstaben ab (`testdesk`). Der Name darf deshalb nur Buchstaben,
Ziffern, `-`, `.` und `+` enthalten, keine Leerzeichen. Clients mit eigenem
Namen überspringen außerdem die Update-Prüfung von RustDesk; der Builder
erzwingt das zusätzlich über die Optionen `enable-check-update` und
`allow-auto-update`.

Der Copyright-Vermerk von RustDesk im Über-Dialog und in den
Programm-Metadaten bleibt erhalten, ebenso „Powered by RustDesk“ auf dem
Startbildschirm. Der Builder ergänzt „Modified by <Firma>, <Datum>“ und, falls
angegeben, die URL des Quelltexts. Mit einer Homepage im Profil öffnen die
Website- und Datenschutz-Links des Clients diese statt rustdesk.com; unter
Windows zeigt das MSI einen AGPL-Lizenzhinweis.

## Gebaute Clients weitergeben (AGPL)

Ein gebauter Client ist eine geänderte Fassung von RustDesk und steht unter
der AGPL-3.0. Wer ihn an andere weitergibt, muss ihnen auch den vollständigen
Quellcode zugänglich machen, die Copyright-Vermerke erhalten und kenntlich
machen, dass er geändert wurde. Der Builder hilft dabei:

- neben jedes Paket legt er `<Name>_<Version>_source.tar.gz` mit dem
  gepatchten Quellbaum, `patches.diff` (alle Änderungen gegenüber Upstream),
  `SOURCE-INFO.txt` (Upstream-Commits) und dem Build-Rezept;
- der Über-Dialog zeigt den Änderungsvermerk und deine Quelltext-URL
  (Profilfeld `source-url`).

Die eingebettete Konfiguration ist Teil des Quellcodes. Für einen Client, den
du weitergibst, gehören daher keine Geheimnisse wie voreingestellte Passwörter
ins Profil.

## Hinweise

- Beim Prüfen eines Schlüssels wird eine Verbindungsanfrage mit diesem
  Schlüssel gesendet. Ein falscher oder leerer Schlüssel hinterlässt eine
  Warnung im Server-Log. Die Netzsuche prüft keine Schlüssel.
- Der Server-Schlüssel lässt sich nicht über das Netz auslesen (der
  Open-Source-Server hat keinen Schlüsselaustausch). Er steht in
  `id_ed25519.pub` im Datenverzeichnis des Servers.
- Den Builder-Signaturschlüssel geheim halten: Wer ihn hat, kann jeden damit
  gebauten Client umkonfigurieren.
- Ohne Builder-Schlüssel wird die eingebettete Konfiguration mit einem
  Einmalschlüssel signiert: Der Client funktioniert genauso, lässt sich aber
  später nicht per `custom.txt` umkonfigurieren.
- Der Firmenname darf keine Anführungszeichen, Backslashes und keines der
  Zeichen `` ` $ % & | < > ^ ; `` enthalten; Homepage und Quelltext-URL müssen
  http(s)-URLs sein. Diese Werte landen in Paketskripten, Installern und
  Programm-Metadaten.

## Lizenz

AGPL-3.0-only, wie RustDesk selbst. Dieses Repository enthält keinen
RustDesk-Code; siehe [NOTICE](NOTICE).
