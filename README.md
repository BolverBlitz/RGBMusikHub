# RGBMusikHub

RGBMusikHub analysiert den Windows-Systemton in Echtzeit und rendert musikreaktive Effekte auf RGB- und RGBW-Strips mit WLED. Die Anwendung läuft als lokaler Benutzerprozess; ihre deutschsprachige Oberfläche ist unter `http://127.0.0.1:8787` erreichbar.

## Funktionen

- WASAPI-Loopback vom Standardgerät oder einem fest gewählten Audioausgang
- mehrere WLED-Controller und mehrere GPIO-Ausgänge pro Controller über UDP Realtime DRGB/DRGBW
- frei zeichnbare 2D-Polylinien mit physischem LED-Index und Richtung
- Gruppen über ganze Strips oder Teilbereiche
- Amplitude, logarithmisches Frequenzspektrum, chromatisches Noteflow und adaptive Bass-/Drum-Erkennung
- Bass-Spektralfluss und Drum-Pulse über den ganzen Strip sowie percussion-gesteuerte Flow-Partikel
- Echtzeit-Takt-Sync mit automatischer BPM-/Phasenerkennung, adaptiver Unterteilung und Beat-gesteuertem Noteflow
- RGBW-Weißextraktion, Gradienten, Filter, Glättung und Live-Vorschau
- mehrere Layouts und Presets, JSON-Import/-Export und Benutzer-Autostart

## Entwicklung

Voraussetzungen sind Node.js 22+ und die aktuelle stabile Rust-Toolchain für MSVC.

```powershell
cd frontend
npm install
npm run build
cd ..
cargo run
```

Beim manuellen Start öffnet die Anwendung den Browser. `rgb-musik-hub.exe --background` startet ohne Browserfenster. Ein erneuter Start öffnet die bereits laufende Instanz.

## Tests und Release

```powershell
cd frontend
npm run lint
npm run build
cd ..
cargo fmt -- --check
cargo clippy --all-targets -- -D warnings
cargo test
cargo build --release
```

Die portable Datei liegt danach unter `target/release/rgb-musik-hub.exe`. Die Weboberfläche muss vor dem Rust-Release-Build erzeugt werden, da sie in die EXE eingebettet wird.

## WLED

Auf dem Controller muss **Receive UDP realtime** aktiviert sein. RGBMusikHub verwendet den von WLED gemeldeten UDP-Port (standardmäßig `21324`) und setzt einen Realtime-Timeout von zwei Sekunden. Große Controller-Frames werden automatisch als mehrere indexierte DNRGB-/DNRGBW-Pakete übertragen; unterstützt werden bis zu 16.384 logische LEDs pro Controller.

Die unter **LED Preferences** in WLED eingerichteten Ausgänge (Startindex, Länge, GPIO und Umkehrung) werden über `/json/cfg` eingelesen und können einzeln als Strips im 2D-Layout verwendet werden. Falls eine WLED-Version diese Schnittstelle nicht bereitstellt, lassen sich die Ausgänge in RGBMusikHub manuell spiegeln. RGBMusikHub verändert die GPIO-Konfiguration in WLED nicht. Beim Senden erhält WLED weiterhin einen vollständigen logischen Frame pro Controller und verteilt dessen Indexbereiche selbst auf die konfigurierten GPIO-Ausgänge.

Mehrere GPIO-Ausgänge dürfen denselben logischen LED-Bereich verwenden. Sie zeigen dann denselben Inhalt parallel, beispielsweise zwei U-Seiten mit jeweils Start 300 und Länge 300. RGBMusikHub fasst solche Alias-Bereiche innerhalb derselben Effektgruppe zusammen; getrennte Effekte sind auf identischen logischen Adressen technisch nicht möglich.

Konfiguration und Logs liegen unter `%APPDATA%\RGBMusikHub`. Beim Stoppen endet nur der UDP-Stream; WLED übernimmt nach dem Timeout wieder seinen vorherigen Zustand.

## Grenzen

Der erste Release unterstützt Windows 10/11 und Systemaudio. Mikrofone, DDP, Remote-Zugriff und Effekt-Layer sind nicht enthalten. Noteflow ist eine spektrale Echtzeit-Schätzung und keine MIDI-Transkription.

## Lizenz

MIT
