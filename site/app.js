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
  refactor: {
    question: "Can we read a row after the block?",
    baseline: "Both versions read the first row. A test with an array passes, so the helper looks safe.",
    lines: [
      "# Read inside the block", "stream.each do |row|", "  read(row)", "  break", "end", "",
      "# Return the row, then read it", "row = first_row(stream)", "read(row)"
    ],
    hot: [3, 9],
    note: "Sample check · ruby-ir realize compares five variants across 308 cases each. This demo shows two lifetime rules.",
    probe: "What happens on block exit?",
    options: ["Row stays valid", "Row expires"],
    cases: [
      {
        answer: "ruby-ir compares the order of events. The data matches, but the helper moves the read past cleanup.",
        evidence: "Original   read → release\nHelper     release → read",
        decision: "The two versions agree on values only while the row stays valid."
      },
      {
        answer: "ruby-ir checks a stream that releases the row on block exit. The helper now returns a row that has already expired.",
        evidence: "Original   read → release → OK\nHelper     release → expired_row",
        decision: "Keep the read inside the block. A helper can yield the row while it is valid."
      }
    ],
    doc: "row-equivalence", action: "Reproduce the check ↗"
  },
  feature: {
    question: "Which method should power peak detection?",
    baseline: "Both methods collect sensor readings. Either looks usable if you only test positive peaks.",
    lines: [
      "# bands", "readings = []", "sweep.each { |x| readings << x }", "",
      "# coordinates", "points = [[0, 0]]", "sweep.each_with_index do |x, i|", "  points << [x, i]", "end"
    ],
    hot: [2, 6],
    note: "Sample check · ruby-ir pattern identifies the two starting values. The agent can turn that difference into a regression test.",
    probe: "Try a set of readings",
    options: ["[3, 8, 5]", "[−9, −4, −6]"],
    cases: [
      {
        answer: "ruby-ir matches the loops and flags a different starting value. The extra zero in coordinates is harmless on this input.",
        evidence: "Measured peak    8\nWith extra zero  8",
        decision: "Try negative readings to see when the choice matters."
      },
      {
        answer: "ruby-ir traces an extra zero back to the initial point in coordinates. It can outrank every real measurement.",
        evidence: "Measured peak   −4\nWith extra zero  0",
        decision: "Reuse bands(...).max and test the all-negative case."
      }
    ],
    doc: "feature-development", action: "See the implementation ↗"
  }
};

const caseButtons = document.querySelectorAll("[data-case]");
function chooseCase(example, index) {
  const result = example.cases[index];
  caseButtons.forEach((button, i) => button.setAttribute("aria-pressed", String(i === index)));
  for (const key of ["answer", "evidence", "decision"]) select("#" + key).textContent = result[key];
}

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
    question: example.question,
    baseline: example.baseline,
    detail: example.action,
    "probe-label": example.probe,
    "sample-note": example.note
  })) select("#" + key).textContent = value;
  caseButtons.forEach((button, i) => {
    button.textContent = example.options[i];
    button.onclick = () => chooseCase(example, i);
  });
  chooseCase(example, 1);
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
    prompt: "Use $ruby-ir:ruby-feature to find where to add peak detection to Spectrometer without reading the stream twice."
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
const indexCommands = select("#index-code");
renderCommands(indexCommands, indexCommands.textContent.split("\n"));
function chooseSource(id) {
  const source = id === "github" ? `--git ${repository} ` : "";
  renderCommands(select("#install-code"), [
    `cargo install --locked ${source}ruby-ir-cli`,
    "ruby-ir --version"
  ]);
  select('[data-copy="install-code"]').textContent = "Copy";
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
for (const [key,render] of [["example",chooseExample],["source",chooseSource],["setup",chooseSetup]]) {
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
