// Small DOM helpers.
//
// Every element in the UI is built with these, and every piece of user text
// enters through `text` (i.e. `textContent`). That is the structural fix for
// the v1 attribute-injection bug: markup is never assembled by string
// concatenation, so no value can ever be re-parsed as HTML — an `"` in a task
// id stays a `"`.

/**
 * Create an element.
 *
 * `props` accepts `class`, `text`, `html` (trusted markup only), `dataset`,
 * `attrs`, `on` and `style` alongside plain properties. Anything else is
 * assigned directly, so `value`/`checked`/`disabled` behave as expected.
 */
export function el(tag, props = {}, children = []) {
  const node = document.createElement(tag);

  for (const [key, value] of Object.entries(props)) {
    if (value === null || value === undefined || value === false) continue;
    switch (key) {
      case 'class':
        node.className = value;
        break;
      case 'text':
        node.textContent = String(value);
        break;
      case 'html':
        // Reserved for markup this codebase authored, never for user input.
        node.innerHTML = value;
        break;
      case 'dataset':
        for (const [dataKey, dataValue] of Object.entries(value)) {
          if (dataValue !== null && dataValue !== undefined) {
            node.dataset[dataKey] = String(dataValue);
          }
        }
        break;
      case 'attrs':
        for (const [attrName, attrValue] of Object.entries(value)) {
          if (attrValue !== null && attrValue !== undefined && attrValue !== false) {
            node.setAttribute(attrName, String(attrValue));
          }
        }
        break;
      case 'on':
        for (const [eventName, handler] of Object.entries(value)) {
          node.addEventListener(eventName, handler);
        }
        break;
      case 'style':
        if (typeof value === 'string') {
          node.setAttribute('style', value);
        } else {
          Object.assign(node.style, value);
        }
        break;
      default:
        node[key] = value;
    }
  }

  append(node, children);
  return node;
}

/** Append children, flattening arrays and skipping nullish entries. */
export function append(parent, children) {
  const list = Array.isArray(children) ? children : [children];
  for (const child of list) {
    if (child === null || child === undefined || child === false) continue;
    if (Array.isArray(child)) {
      append(parent, child);
      continue;
    }
    parent.append(child.nodeType ? child : document.createTextNode(String(child)));
  }
  return parent;
}

/** Replace every child of `parent` with `children`. */
export function replace(parent, children) {
  parent.textContent = '';
  return append(parent, children);
}

/** Shorthand for a text-only element. */
export function text(tag, value, props = {}) {
  return el(tag, { ...props, text: value });
}

/** Shorthand for an SVG element; `html` is required because SVG needs a namespace. */
export function icon(markup, cls = 'ic') {
  const span = el('span', { class: cls, attrs: { 'aria-hidden': 'true' } });
  span.innerHTML = markup;
  return span;
}

/** Clear `node` and hide it. */
export function hide(node) {
  node.hidden = true;
  node.setAttribute('aria-hidden', 'true');
}

/** Show `node`. */
export function show(node) {
  node.hidden = false;
  node.removeAttribute('aria-hidden');
}

/** Set visible/hidden from a boolean without touching other attributes. */
export function setVisible(node, visible) {
  if (visible) show(node);
  else hide(node);
}

/**
 * Whether two DOM trees can be patched instead of replaced.
 *
 * Used by the task list to keep focus and scroll position while re-rendering —
 * the v1 code rewrote `innerHTML` on every keystroke, which is why editing a
 * title lost the caret.
 */
export function sameShape(a, b) {
  if (!a || !b) return false;
  if (a.nodeType !== b.nodeType) return false;
  if (a.nodeType !== 1) return true;
  return a.tagName === b.tagName;
}
