/** Text that is safe as a part of a page. Only `html` makes it. */
class Markup {
  readonly text: string;

  constructor(text: string) {
    this.text = text;
  }
}

export type { Markup };

type Part = Markup | ReadonlyArray<Markup> | number | string;

const ESCAPES: Readonly<Record<string, string>> = {
  '"': "&quot;",
  "&": "&amp;",
  "'": "&#39;",
  "<": "&lt;",
  ">": "&gt;",
};

const render = (part: Part): string => {
  if (part instanceof Markup) {
    return part.text;
  }
  if (typeof part === "object") {
    return part.map(({ text }) => text).join("");
  }
  return String(part).replaceAll(/["&'<>]/gu, (character) => ESCAPES[character] ?? character);
};

/** Makes a part of a page. Names and other text in it cannot become elements. */
export const html = (strings: TemplateStringsArray, ...parts: ReadonlyArray<Part>): Markup =>
  new Markup(String.raw({ raw: strings }, ...parts.map((part) => render(part))));

export const nothing = html``;
