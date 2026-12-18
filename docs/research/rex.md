# Rex and a Host browser for Stampede

Investigated 2026-12-17 from source and documentation. No Stampede benchmarks.

**Try one Browser Tab that lets a phone watch and take over the Agent’s actual page.** Keep Stampede’s web UI and the current preview. The strongest reason to stream is sharing the same live page, including its form state, cookies and network environment.

## What the Rex demos show

[Rex](https://www.superlogical.com/rex/docs/what-is-rex) keeps shells and terminal state on its server. Its overview describes terminal blocks. The [API reference](https://www.superlogical.com/rex/docs/reference/api) also mentions block plugins. I found no documented interface for embedding an arbitrary live application window in Stampede. Rex’s own [`rex open`](https://www.superlogical.com/rex/docs/reference/cli) can forward a localhost port and launch the viewer’s browser.

[Hashimoto describes](https://www.developing.dev/p/e079-mitchell-hashimoto) multiplexing terminals over one connection (48:00), giving input separate flow control and letting a client decline images (53:12). The [Rex changelog](https://www.superlogical.com/rex/changelog) describes how the server reads local files referenced by Kitty graphics commands and sends their image data to remote viewers.

[terminal-browser](https://github.com/zenbu-labs/terminal-browser#how-does-it-work) supplies the browser. It renders Chromium offscreen in Electron, sends changed regions as Kitty graphics, then converts terminal input to browser events. Its [recommended SSH mode](https://github.com/zenbu-labs/terminal-browser#ssh) runs Chromium on the viewer and proxies requests to the remote computer to avoid transferring frames and waiting for input to travel back.

## Where it would help

- Stampede already [keeps Terminals alive on the Host](../adr/0005-terminals-outlive-server.md) and [renders incoming bytes on each Device with Ghostty](../../web/src/lib/shell/TerminalView.svelte). For a separate performance experiment, measure reconnect time with deep scrollback. The [holder](../../crates/stampede/src/holder.rs) builds a snapshot including history on attach. Try sending the visible screen first and loading older lines afterward.
- The [Browser preview](../adr/0012-browser-previews-use-separate-origins.md) proxies HTTP and WebSockets, but JavaScript runs on the Device. A page on port 5173 calling a hardcoded `localhost:3000` reaches the phone. Running the page on the Project’s Host fixes that case and keeps sequential API calls local. Scrolling and typing then need a network round trip for visual feedback.
- [Stampede’s Agent tools](../../crates/stampede/src/stampede_browser.rs) already support a Host browser profile through [OpenCode Browse](https://github.com/anomalyco/browse), with Website access checks. The missing link is showing that same tab on a Device. Pause Agent input during takeover and recheck Website access before resuming. Limit the viewer to the selected tab and keep browser debugging endpoints private.

Start on a local Project. For a [Cloud Host](../adr/0017-cloud-hosts-run-their-own-stampede.md), Chromium would need to run there for the same localhost behavior. Running it on the Home Host would still require [port forwarding](../../crates/stampede/src/browser.rs).

## Smallest useful experiment

Use [agent-browser streaming](https://agent-browser.dev/streaming) as a reference. It sends JPEG frames over WebSocket and accepts mouse, keyboard and touch input. Its busy-page example at 1280×720 and quality 80 costs about 54 KB per frame, or **4.3 Mbps at 10 fps** before base64 and transport overhead. Actual costs depend on the page and codec. Drop stale frames, pause capture when hidden and keep frames out of [Stampede’s interactive message queue](../../crates/stampede/src/device.rs).

First verify capture and control of the same tab while Browse is attached, including when the Host window is in the background. Chrome’s experimental [page screencast](https://github.com/ChromeDevTools/devtools-protocol/blob/master/pdl/domains/Page.pdl#L1137) covers page content. Full browser controls and DevTools need separate work. Opening DevTools can [detach the debugger extension](https://developer.chrome.com/docs/extensions/reference/api/debugger#event-onDetach). Check whether Browse can resume afterward. For a phone, try Console and Network views backed by [Browse’s existing tools](https://github.com/anomalyco/browse#tools), along the lines of the [agent-browser dashboard](https://agent-browser.dev/dashboard).

Compare the preview and the stream on Wi-Fi and cellular. Measure first usable paint, tap-to-paint latency, bytes during scrolling and idle, and Host CPU and memory. Test a multi-port app, then disconnect the phone halfway through a form and resume on another Device. A successful handoff would justify the option even if ordinary pages stay faster in the preview.
