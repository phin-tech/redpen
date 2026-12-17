// Red Pen in Herdr: a sidebar (`sidebar.js`), and with props `{view: "review", folder}` a review pane (`review.js`).
import { View } from "gpui-kit";
import { props } from "herdr";
import { sidebar } from "./sidebar.js";
import { review } from "./review.js";

export default class RedPen extends View {
  init(_props, cx) {
    const p = props() ?? {};
    this.part = p.view === "review" ? review : sidebar;
    if (this.part === review) review.init(this, p.folder, cx);
    else sidebar.init(this, cx);
  }

  render(cx) {
    return this.part.render(this, cx);
  }
}
