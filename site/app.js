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

const install = "cargo install --locked --path crates/cli";
const quickstart = {
  cli: [install, "cd /path/to/ruby-project", "ruby-ir index .", "ruby-ir explain 'Mixer#dispense'"],
  claude: [install, 'claude plugin marketplace add "$PWD"', "claude plugin install ruby-ir@ruby-ir-tools"],
  codex: [install, 'codex plugin marketplace add "$PWD"', "codex plugin add ruby-ir@ruby-ir-tools"],
  mcp: [install, "ruby-ir mcp --root /path/to/ruby-project"]
};
const instructions = {
  cli: "Replace the path and method with your own. Keep the .ruby-ir/ index private.",
  claude: "Open Claude Code in your Ruby project. Try /ruby-ir:ruby-feature to plan a change.",
  codex: "Start a new Codex session in your Ruby project and ask $ruby-inspect to trace a method.",
  mcp: "Use the last command as your client's stdio server. Replace the path with your Ruby project root."
};
function chooseSetup(id) {
  select("#commands").textContent = quickstart[id].join("\n");
  select("#instructions").textContent = instructions[id];
  select("#copy").textContent = "Copy";
}
for (const [key,render] of [["example",chooseExample],["setup",chooseSetup]]) {
  const buttons = document.querySelectorAll("[data-" + key + "]");
  buttons.forEach(button => button.addEventListener("click", () => {
    buttons.forEach(other => other.setAttribute("aria-pressed", String(other === button)));
    render(button.dataset[key]);
  }));
  render(buttons[0].dataset[key]);
}
select("#copy").addEventListener("click",async () => {
  const commands = select("#commands");
  try {
    await navigator.clipboard.writeText(commands.textContent);
    select("#copy").textContent = "Copied ✓";
  } catch {
    const range = document.createRange();
    range.selectNodeContents(commands);
    window.getSelection().removeAllRanges();
    window.getSelection().addRange(range);
    select("#copy").textContent = "Selected";
  }
});
