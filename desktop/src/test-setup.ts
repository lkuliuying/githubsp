// happy-dom 取消 Web Animation 时会拒绝 finished，使用 Motion 自带的 JS 动画后端。
Reflect.deleteProperty(Element.prototype, "animate");
