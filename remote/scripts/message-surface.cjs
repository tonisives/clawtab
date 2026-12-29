const fs = require("node:fs");
const path = require("node:path");

// Metro bundles this document for both iframe and WKWebView hosts.
function messageDocument(root = path.resolve(__dirname, "../../shared/src/nfn")) {
  const read = name => fs.readFileSync(path.join(root, name), "utf8");
  return read("surface.html")
    .replace('content="width=device-width,initial-scale=1"', 'content="width=device-width,initial-scale=1,maximum-scale=1,user-scalable=no"')
    .replace("/* NFN_CSS */", read("surface.css") + `
html,body{width:100%;height:var(--message-height,100%);background:#161616;overflow:hidden;-webkit-text-size-adjust:100%;text-size-adjust:100%}
body{display:flex;justify-content:center;touch-action:pan-y}
.message,.message-thread,.logs,.logs span{-webkit-user-select:text;user-select:text;-webkit-touch-callout:default}
.logs.native-text-selection,.logs.native-text-selection *{-webkit-user-select:none;user-select:none;-webkit-touch-callout:none}
.message,.message-thread,.details-content,.heading{touch-action:pan-y}
.gallery-page{position:fixed;display:flex;flex-direction:column;background:#161616;overflow:hidden;pointer-events:none;z-index:2}
.gallery-page>.card{flex:1;height:100%;min-height:0}
#surface[data-paging]>.card{will-change:transform}
#surface,#surface.details-open,#surface.pill{width:100%;height:100%;max-width:100%;max-height:100%;border:0;border-radius:0;box-shadow:none}
#surface{height:100%;min-height:0;--surface-max-height:var(--message-height,100dvh)}
.queue{flex:1;height:auto;padding-bottom:max(6px,var(--message-safe-bottom,env(safe-area-inset-bottom,0px)))}
.card{overflow-y:auto;padding-bottom:calc(12px + var(--message-safe-bottom,env(safe-area-inset-bottom,0px)))}
.details-open .card{overflow:hidden}
.controls .footer-actions button{min-height:44px}
.controls .details-toggle{min-height:36px;min-width:24px;padding:4px}
.top .brand{pointer-events:none}
button.bar-toggle{touch-action:auto;cursor:pointer}
button,input,select,textarea{font-size:16px}
button{min-height:44px;border-radius:999px;padding:8px 16px;font-size:14px;font-weight:600}
button.utility:not(.icon-button):not(.close):not(.nav-step):not(.menu-link):not(.session-action):not(.reply-toggle):not(.auto-yes-switch):not(.todo-toggle):not([role="tab"]){min-height:44px;padding:8px 16px;border:1px solid var(--line);background:#202020;color:var(--accent);border-radius:999px;font-size:14px;font-weight:600}
button.utility:not(.icon-button):not(.close):not(.nav-step):not(.menu-link):not(.session-action):not(.reply-toggle):not(.auto-yes-switch):not(.todo-toggle):not([role="tab"]):hover{background:#292929}
button.primary,.actions button,button.open-session,button.send{min-height:44px;padding:8px 16px;border-radius:999px;font-size:14px;font-weight:600;color:var(--accent);border-color:var(--accent);background:#7986cb1a}
button.primary:hover,.actions button:hover,button.open-session:hover,button.send:hover{background:#7986cb30}
button:active:not(:disabled){opacity:.65}
button.bar-toggle,button.todo-toggle{min-height:0}
button.icon-button{min-height:36px;border-radius:999px}
button.close,button.nav-step{min-height:36px;min-width:36px;padding:4px}
button.queue-item,button.menu-link,button.reply-toggle{border-radius:6px}
.segments:not(.segmented-control) button{min-height:36px;padding:4px 12px;border:0;border-radius:6px;background:transparent;color:var(--muted)}
.segments:not(.segmented-control) button[aria-selected="true"]{background:#38383a;color:#e4e4e4}
button.auto-yes-button{width:100%;min-height:44px;padding:8px 16px;border-radius:999px;text-align:center}
.todo-agent{margin-top:0}
.todo-heading,.todo-row{align-items:center}
.todo-add{grid-template-columns:minmax(0,1fr) auto}
.icon-button{min-height:36px}
.controls.session-controls{grid-template-columns:minmax(0,1fr);gap:0;margin-left:0;margin-right:0}
.controls .details-toggle{display:none}
.session-controls .footer-actions{grid-column:1;justify-self:stretch;width:100%}
.footer-actions.segmented-control{display:flex;padding:0;border:1px solid #7986cb80;border-radius:999px;background:#7986cb80;gap:1px;overflow:hidden}
.controls .footer-actions.segmented-control button{flex:1 1 auto;min-width:0;max-width:none;margin:0;border:0;border-radius:0;padding:8px;font-family:inherit;font-size:14px;line-height:20px;font-weight:600;color:#aeb8ed;background:#272727;white-space:nowrap;overflow:visible;text-overflow:clip}
.controls .footer-actions.segmented-control button:is(:hover,:active,[aria-expanded="true"]){background:#313131;color:#aeb8ed}

.native-chrome>.top{display:none}
.native-chrome .footer-actions{display:none}
.native-mobile.native-chrome>.card>.heading{display:none}
.native-mobile .details-content{margin-top:8px;min-height:120px;max-height:none;flex:1 1 120px}
.native-mobile .card,.native-mobile .message-content,.native-mobile .details-content,.native-mobile .log-output{min-width:0;max-width:100%;overflow-x:hidden}
.native-mobile .logs{box-sizing:border-box;width:100%;min-width:0;white-space:pre-wrap;overflow-wrap:anywhere;font-size:12px;line-height:16px;border:0;border-radius:0;background:#000000;padding:8px;margin:0}
.phone-landscape .native-mobile.shell-only .logs{font-size:8px;line-height:12px}
.native-mobile.details-open>.card{flex:1;min-height:0}
.details-open:not(.shell-reply)>.card{padding:12px 0 calc(12px + var(--message-safe-bottom,env(safe-area-inset-bottom,0px)))}
.details-open:not(.shell-reply)>.card>.heading,.details-open:not(.shell-reply) .message-content>:not(.details-content),.details-open:not(.shell-reply)>.card>.answer-auto-yes,.details-open:not(.shell-reply)>.card>.answer-row,.details-open:not(.shell-reply)>.card>.reply,.details-open:not(.shell-reply)>.card>.notice{margin-left:12px;margin-right:12px}
.native-chrome.details-open>.card>.controls{display:none}
.details-open .details-content{background:#000000;scrollbar-width:none}
.details-content::-webkit-scrollbar{display:none}
.details-open>.card>.message-content{padding-inline-end:0;scrollbar-gutter:auto}
.details-open:not(.shell-reply)>.card>.controls{margin-left:12px;margin-right:12px}
.details-content .logs{width:100%;border:0;border-radius:0;margin:0;padding:8px}
.native-mobile.shell-reply>.card{padding:0;display:flex;flex:1;min-height:0;overflow:hidden}
.native-mobile.shell-reply .card>:not(.heading):not(.message-content):not(.shell-keyboard):not(.notice){display:none}
.native-mobile.shell-reply .notice{flex:none;padding:0 12px}
.native-mobile.shell-reply .notice:empty{display:none}
.native-mobile.shell-reply .heading{display:flex;padding:8px 12px}
.native-mobile.shell-reply .heading h1{min-width:0;white-space:normal;text-align:left}
.native-mobile.shell-reply .heading-tools>:not(.options-toggle){display:none}
.native-mobile.shell-reply .source-group{max-width:25%;font-size:12px}
.native-mobile.details-open .details-toggle{display:none}
.shell-only>.top,.shell-only>.card>:not(.message-content):not(.shell-keyboard):not(.notice):not(.answer-row):not(.answer-auto-yes){display:none}
.shell-only:not(.shell-answers)>.card>:is(.answer-row,.answer-auto-yes){display:none}
.shell-only.shell-answers>.card>:is(.answer-row,.answer-auto-yes){margin-left:12px;margin-right:12px}
.native-mobile.shell-only.details-open>.card{padding:0}
.native-mobile.shell-only.shell-answers.details-open>.card{padding-bottom:calc(12px + var(--message-safe-bottom,env(safe-area-inset-bottom,0px)))}
.phone-landscape .native-mobile.shell-only.shell-answers.details-open>.card{padding-bottom:var(--message-safe-bottom,env(safe-area-inset-bottom,0px))}
.native-mobile .answer-row{flex-shrink:0}
.native-mobile .answer-row .actions{display:flex;flex:1;flex-wrap:wrap;width:100%;overflow:visible;gap:8px}
.native-mobile .answer-row .actions button{flex:1 1 auto;min-width:0;max-width:100%;line-height:20px;white-space:normal;overflow-wrap:break-word}
.native-mobile .answer-auto-yes{flex-shrink:0}
.native-mobile .reply,.native-mobile .notice:not(:empty){padding-bottom:16px}
.demo-surface .social-footer .social-decisions{justify-content:center}
.demo-surface .card>.controls,.demo-surface .options-toggle,.demo-surface .card>.reply,.demo-surface:not(.shell-only) .details-content{display:none!important}
.demo-surface .card>.notice{display:none}
.shell-only .message-content>:not(.details-content){display:none}
.shell-only .details-content{margin:0;min-height:0;flex:1}
.native-mobile.shell-reply .message-content{flex:1;min-height:0;display:flex;flex-direction:column}
.native-mobile.shell-reply .message-content>:not(.details-content){display:none}
.native-mobile.shell-reply .details-content{margin:0;min-height:0;flex:1;overflow-y:auto;overflow-x:hidden}
.native-mobile.shell-reply .block-label{display:none}
.shell-keyboard{position:fixed;width:1px;height:1px;opacity:0;left:12px;top:12px;font-size:16px}
.todo-add[hidden]{display:none}
.message{max-height:35dvh}
.message-thread{max-height:35dvh}
.details-content{max-height:50dvh}
`)
    .replace("/* NFN_SETTING_TOOLTIP_CSS */", read("setting-tooltip.css"))
    .replace("/* NFN_SETTING_HELP */", read("setting-help.json"))
    .replace("/* NFN_JS */", ["vendor/marked.js", "vendor/purify.js", "markdown.js", "surface.js"].map(read).join("\n") + "\n" + ["messageSurfacePaging.js", "messageSurfaceViewport.js"]
      .map(name => fs.readFileSync(path.resolve(__dirname, "../src/lib", name), "utf8")).join("\n"));
}

// Shows one Markdown file with the renderer messages use.
function markdownDocument(root = path.resolve(__dirname, "../../shared/src/nfn")) {
  const read = name => fs.readFileSync(path.join(root, name), "utf8");
  return `<!doctype html><html><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1">
<meta http-equiv="Content-Security-Policy" content="default-src 'none'; script-src 'unsafe-inline'; style-src 'unsafe-inline'">
<style>
body{margin:0 auto;max-width:760px;padding:16px;background:#161616;color:#e4e4e4;font:16px/1.55 -apple-system,system-ui,sans-serif;overflow-wrap:anywhere}
h1,h2,h3,h4{line-height:1.25;margin:1.4em 0 .5em}h1{font-size:26px}h2{font-size:21px}h3{font-size:18px}body>:first-child{margin-top:0}
a{color:#aeb8ed}code{font:14px ui-monospace,Menlo,monospace;background:#272727;border-radius:4px;padding:1px 4px}
pre{overflow-x:auto;background:#000;border-radius:6px;padding:12px}pre code{background:none;padding:0;overflow-wrap:normal}
table{display:block;overflow-x:auto;border-collapse:collapse;overflow-wrap:normal}th,td{border:1px solid #38383a;padding:6px 10px;text-align:left}
blockquote{margin:1em 0;padding-left:14px;border-left:2px solid #38383a;color:#98989d}hr{border:0;border-top:1px solid #38383a}
</style></head><body><script type="application/json" id="source">/* FILE_TEXT */</script><script>
${["vendor/marked.js", "vendor/purify.js", "markdown.js"].map(read).join("\n")}
window.nfnMarkdown(document.body, JSON.parse(document.getElementById("source").textContent), href => {
  if (window.parent !== window) window.open(href, "_blank", "noopener"); else location.href = href;
});
</script></body></html>`;
}

function generate() {
  for (const [name, origin, text] of [
    ["messageSurfaceDocument", "surface", messageDocument()],
    ["messageMarkdownDocument", "Markdown renderer", markdownDocument()],
  ]) {
    const target = path.resolve(__dirname, `../src/lib/${name}.generated.ts`);
    const source = `// Generated by remote/scripts/message-surface.cjs from the shared desktop ${origin}.\n`
      + "export default " + JSON.stringify(text) + ";\n";
    if (!fs.existsSync(target) || fs.readFileSync(target, "utf8") !== source) fs.writeFileSync(target, source);
  }
}

module.exports = { messageDocument, markdownDocument, generate };
if (require.main === module) generate();
