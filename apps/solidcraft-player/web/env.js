// The one host function the embedded script engine (QuickJS through rquickjs) imports on the
// web: the wall clock in microseconds. index.html maps the module name "env" here.
export function __rquickjs_host_now_us() {
  return Date.now() * 1000;
}
