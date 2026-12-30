import { Effect } from "effect";

/** Each status shows its own text in `index.html`. */
export type Status = "busy" | "offline" | "shared";

/** Finds an element that is always in `index.html`. */
export const element = <A extends Element>(selector: string, type: new () => A): A => {
  const found = document.querySelector(selector);
  if (found instanceof type) {
    return found;
  }
  throw new TypeError(`The page has no ${selector}`);
};

/** Shows a device in the list until the scope closes. */
export const deviceCard = Effect.fnUntraced(function* (name: string, vendorId: number) {
  const card = yield* Effect.acquireRelease(
    Effect.sync(() => {
      const item = document.createElement("li");
      const template = element("#device", HTMLTemplateElement);
      item.append(document.importNode(template.content, true));
      item.dataset["status"] = "offline";
      item.dataset["vendor"] = vendorId.toString(16);
      item.querySelector("h2")?.append(name);
      element("#devices", HTMLUListElement).append(item);
      return item;
    }),
    (item) =>
      Effect.sync(() => {
        item.remove();
      }),
  );
  return {
    show: (status: Status) =>
      Effect.sync(() => {
        card.dataset["status"] = status;
      }),
  };
});
