use super::recognize::{Plan, Side};
use std::collections::BTreeSet;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Strategy {
    ExtractMethod,
    YieldRow,
    ReturnRow,
    ReaderObject,
    ProjectionStrategy,
}

pub const STRATEGIES: [Strategy; 5] = [
    Strategy::ExtractMethod,
    Strategy::YieldRow,
    Strategy::ReturnRow,
    Strategy::ReaderObject,
    Strategy::ProjectionStrategy,
];
impl Strategy {
    pub fn name(self) -> &'static str {
        match self {
            Self::ExtractMethod => "extract_method",
            Self::YieldRow => "yield_row",
            Self::ReturnRow => "return_row",
            Self::ReaderObject => "reader_object",
            Self::ProjectionStrategy => "projection_strategy",
        }
    }
}

#[derive(Clone, Copy)]
pub struct Fragment<'a> {
    pub name: &'a str,
    pub signature: &'a str,
    pub seed: &'a str,
    pub action: &'a str,
}

pub struct Variant {
    pub strategy: Strategy,
    pub wrappers: [String; 2],
    pub support: String,
    pub helper: Option<String>,
    pub constants: Vec<String>,
    pub added_symbols: Vec<String>,
}

fn camel(s: &str) -> String {
    s.split('_')
        .filter_map(|part| {
            let mut chars = part.chars();
            Some(format!(
                "{}{}",
                chars.next()?.to_ascii_uppercase(),
                chars.as_str()
            ))
        })
        .collect()
}

fn indent(text: &str) -> String {
    text.lines()
        .map(|l| {
            if l.is_empty() {
                String::new()
            } else {
                format!("  {l}")
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn projection(module: &str, s: &Side, f: &Fragment<'_>) -> String {
    let Fragment { seed, action, .. } = f;
    let (result, row) = (&s.result, &s.row);
    format!(
        "module {module}
  def self.initial_result
    {seed}
  end

  def self.append({result}, {row})
    {action}
  end
end
private_constant :{module}"
    )
}

fn wrapper(
    strategy: Strategy,
    s: &Side,
    f: &Fragment<'_>,
    loader: &str,
    helper: &str,
    constant: &str,
) -> String {
    let Fragment {
        signature,
        seed,
        action,
        ..
    } = f;
    let [file, start, sep] = &s.params;
    let (result, row, collection) = (&s.result, &s.row, &s.collection);
    let args = format!("{file}, {start}, {sep}");
    let body = match strategy {
        Strategy::ExtractMethod => format!(
            "{helper}({seed}, {args}) do |{result}, {row}|
  {action}
end"
        ),
        Strategy::ProjectionStrategy => format!("{helper}({constant}, {args})"),
        _ => {
            let visit = match strategy {
                Strategy::YieldRow => format!("{helper}({args})"),
                Strategy::ReturnRow => format!("{helper}({args}).each"),
                Strategy::ReaderObject => format!(
                    "{collection} = {loader}({file}, {sep})
{constant}.new({collection}, {start}).each"
                ),
                _ => unreachable!(),
            };
            format!(
                "{result} = {seed}
{visit} do |{row}|
  {action}
end
{result}"
            )
        }
    };
    format!("{signature}\n{}\nend", indent(&body))
}

fn scan(s: &Side, operation: &str) -> String {
    let (csv, row, counter, start) = (&s.collection, &s.row, &s.counter, &s.params[1]);
    format!(
        "{csv}.each do |{row}|
  {counter} += 1
  next if {counter} < {start}

  if {counter} == {start}
    {operation}
    break
  end
end"
    )
}

fn reader(s: &Side, class: &str) -> String {
    let (csv, start, n) = (&s.collection, &s.params[1], &s.counter);
    let body = indent(&indent(&scan(s, &format!("yield {}", s.row))));
    format!(
        "class {class}
  def initialize({csv}, {start})
    @{csv} = {csv}
    @{start} = {start}
  end

  def each
    {n} = 0
    {csv} = @{csv}
    {start} = @{start}
{body}
  end
end
private_constant :{class}"
    )
}

impl Plan {
    pub fn render(&self, owner: &str, f: [Fragment<'_>; 2], strategy: Strategy) -> Variant {
        let base = f[0].name;
        let singular = base
            .strip_suffix('s')
            .filter(|s| !s.is_empty())
            .unwrap_or(base);
        let helper = match strategy {
            Strategy::YieldRow => format!("with_{singular}_row"),
            Strategy::ReturnRow => format!("select_{singular}_row"),
            _ => format!("collect_{base}"),
        };
        let mut constants = vec![];
        let mut added = vec![];
        let s = &self.sides[0];
        let (result, n, csv, row) = (&s.result, &s.counter, &s.collection, &s.row);
        let [file, start, sep] = &s.params;
        let args = format!("{file}, {start}, {sep}");
        let loader = &self.loader;
        let mut parts = vec![];
        let mut private = None;
        if strategy == Strategy::ReaderObject {
            let class = format!("{}Reader", camel(singular));
            parts.push(reader(s, &class));
            added.extend(["initialize", "each"].map(|name| format!("{owner}::{class}#{name}")));
            constants.push(class);
        } else {
            let taken: BTreeSet<_> = s
                .params
                .iter()
                .chain([result, n, csv, row, loader])
                .collect();
            let mut policy = "projection".to_string();
            while taken.contains(&policy) {
                policy.push('_');
            }
            let (params, setup, operation, tail) = match strategy {
                Strategy::ExtractMethod => (
                    format!("{result}, {args}"),
                    String::new(),
                    format!("yield {result}, {row}"),
                    format!("\n{result}"),
                ),
                Strategy::YieldRow => (args, String::new(), format!("yield {row}"), String::new()),
                Strategy::ReturnRow => (
                    args,
                    format!("{result} = []\n"),
                    format!("{result} << {row}"),
                    format!("\n{result}"),
                ),
                Strategy::ProjectionStrategy => {
                    for (side, fragment) in self.sides.iter().zip(&f) {
                        let module = format!("{}Projection", camel(fragment.name));
                        parts.push(projection(&module, side, fragment));
                        added.extend(
                            ["initial_result", "append"]
                                .map(|name| format!("{owner}::{module}.{name}")),
                        );
                        constants.push(module);
                    }
                    (
                        format!("{policy}, {args}"),
                        format!("{result} = {policy}.initial_result\n"),
                        format!("{policy}.append({result}, {row})"),
                        format!("\n{result}"),
                    )
                }
                Strategy::ReaderObject => unreachable!(),
            };
            let body = format!(
                "{setup}{n} = 0\n{csv} = {loader}({file}, {sep})\n{}{tail}",
                scan(s, &operation)
            );
            parts.push(format!(
                "def {helper}({params})\n{}\nend\nprivate :{helper}",
                indent(&body)
            ));
            added.push(format!("{owner}#{helper}"));
            private = Some(helper.clone());
        }
        let wrappers = [0, 1].map(|i| {
            let constant = match strategy {
                Strategy::ReaderObject => &constants[0],
                Strategy::ProjectionStrategy => &constants[i],
                _ => "",
            };
            wrapper(strategy, &self.sides[i], &f[i], loader, &helper, constant)
        });
        Variant {
            strategy,
            wrappers,
            support: parts.join("\n\n"),
            helper: private,
            constants,
            added_symbols: added,
        }
    }
}
