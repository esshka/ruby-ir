"use strict";

const select = (selector) => document.querySelector(selector);
const repo = document.querySelector('meta[name="repository"]')?.content;
const onPages = location.hostname.endsWith(".github.io");
const slug = repo || (onPages && location.pathname.split("/")[1]
  ? location.hostname.split(".")[0] + "/" + location.pathname.split("/")[1] : "");
const github = /^[a-zA-Z0-9_.-]+\/[a-zA-Z0-9_.-]+$/.test(slug) ? "https://github.com/" + slug : "";

function link(anchor, path) {
  if (github) anchor.href = github + (path ? "/blob/HEAD/" + path : "");
  else if (path) anchor.href = "../" + path;
  else {
    anchor.href = "#guides";
    anchor.textContent = "Docs ↓";
  }
}
document.querySelectorAll("[data-repo]").forEach(a => link(a, a.dataset.repo));

const examples = {
  feature: {
    label: "Feature  /  Trace the input",
    question: "Where should peak detection live?",
    answer: "Reuse bands. It returns the measured levels. The coordinates method adds a reference point, which can turn the peak of a negative sweep into a misleading zero.",
    lines: [
      "def bands(device, channel, mode)", "  readings = []", "  # ... select a sweep", "  sweep.each { |x| readings << x }", "  readings", "end", "",
      "def peak(device, channel, mode)", "  bands(device, channel, mode).max", "end"
    ],
    hot: [4, 9],
    evidence: "levels    [−9, −4, −6] → −4\nempty     []           → nil",
    doc: "feature-development", action: "Read the feature guide ↗"
  },
  refactor: {
    label: "Refactor  /  Compare effects",
    question: "Can the helper return the sweep?",
    answer: "A stream can release its buffer when the callback ends. Reading it later changes the order of effects. Yielding the sweep keeps the read inside its lifetime.",
    lines: [
      "# Original", "stream.each do |sweep|", "  read(sweep)", "  break", "end", "", "# Proposed change", "saved = first_sweep(stream)", "read(saved)", ""
    ],
    hot: [3, 9],
    evidence: "original   enter → read → release\ndelayed    enter → release → read",
    doc: "row-equivalence", action: "Inspect the counterexample ↗"
  }
};
function chooseExample(id) {
  const example = examples[id];
  select("#code").replaceChildren(...example.lines.map((line, index) => {
    const row = document.createElement("span");
    const number = document.createElement("i");
    number.textContent = String(index + 1).padStart(2,"0");
    number.ariaHidden = "true";
    row.append(number, line);
    if (example.hot.includes(index + 1)) row.className = "hot";
    return row;
  }));
  for (const [key, value] of Object.entries({
    status:example.label, question:example.question, answer:example.answer, evidence:example.evidence, detail:example.action
  })) select("#" + key).textContent = value;
  link(select("#detail"), "docs/" + example.doc + ".md");
}

const repository = "https://github.com/esshka/ruby-ir.git";
const plugin = "ruby-ir@ruby-ir-tools";
const quickstart = {
  claude: {
    commands: [`claude plugin marketplace add ${repository}`, `claude plugin install ${plugin}`, `claude plugin details ${plugin}`],
    instructions: "Look for three skills and one MCP server. The plugin starts the server for you.",
    label: "Claude Code",
    prompt: "/ruby-ir:ruby-feature Where can I add peak detection to Spectrometer without reading the stream twice?"
  },
  codex: {
    commands: [`codex plugin marketplace add ${repository}`, `codex plugin add ${plugin}`, "codex plugin list --marketplace ruby-ir-tools --json"],
    instructions: 'Look for "enabled": true. The plugin starts the MCP server for you.',
    label: "Codex",
    prompt: "Use $ruby-feature to find where to add peak detection to Spectrometer without reading the stream twice."
  },
  cli: {
    commands: ["ruby-ir diagnostics", "ruby-ir sites capture"],
    instructions: "Use the CLI directly. Replace capture with a method name to find possible call sites.",
    title: "Inspect a method",
    tip: "Replace the sample symbol with one from your project. Check which calls the method makes.",
    label: "Terminal",
    prompt: "ruby-ir explain 'Spectrometer#bands'"
  },
  mcp: {
    commands: ["ruby-ir mcp --help"],
    instructions: "For other clients, check the server options. The two plugins already include this setup.",
    title: "Connect over stdio",
    tip: "In your MCP client, set the absolute project path and request ruby_ir_stats to verify the connection.",
    label: "Client configuration · JSON",
    prompt: JSON.stringify({mcpServers:{"ruby-ir":{command:"ruby-ir",args:["mcp","--root","/path/to/ruby-project"]}}}, null, 2)
  }
};
// Wrap long commands under their first word. Keep literal newlines for copying.
function renderCommands(code, lines) {
  code.replaceChildren();
  lines.forEach((line, index) => {
    if (index) code.append("\n");
    const row = document.createElement("span");
    row.textContent = line;
    code.append(row);
  });
}
for (const id of ["install-code", "index-code"]) {
  const code = document.getElementById(id);
  renderCommands(code, code.textContent.split("\n"));
}
function chooseSetup(id) {
  const setup = quickstart[id];
  renderCommands(select("#commands"), setup.commands);
  select("#instructions").textContent = setup.instructions;
  select("#ask-title").textContent = setup.title || "Ask your first question";
  select("#ask-tip").textContent = setup.tip || "Start a new chat in your Ruby project. Adapt this example to the class and feature you have in mind.";
  select("#prompt-label").textContent = setup.label;
  select("#prompt").textContent = setup.prompt;
  for (const button of document.querySelectorAll('[data-copy="commands"], [data-copy="prompt"]')) {
    button.textContent = "Copy";
  }
}
for (const [key,render] of [["example",chooseExample],["setup",chooseSetup]]) {
  const buttons = document.querySelectorAll("[data-" + key + "]");
  buttons.forEach(button => button.addEventListener("click", () => {
    buttons.forEach(other => other.setAttribute("aria-pressed", String(other === button)));
    render(button.dataset[key]);
  }));
  render(buttons[0].dataset[key]);
}
for (const button of document.querySelectorAll("[data-copy]")) {
  button.addEventListener("click", async () => {
    const code = document.getElementById(button.dataset.copy);
    const text = code.textContent;
    try {
      await navigator.clipboard.writeText(text);
      if (code.textContent === text) button.textContent = "Copied ✓";
    } catch {
      const range = document.createRange();
      range.selectNodeContents(code);
      window.getSelection().removeAllRanges();
      window.getSelection().addRange(range);
      button.textContent = "Selected";
    }
  });
}
