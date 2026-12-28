// 只给 npm run pack:dev 用：打包出的 Grimaud.app 只是外壳，代码从仓库的 out/ 加载。
// 改代码后只需 npm run build，不用重新打包，macOS 的系统授权也就不会失效。
// 位置：dist/mac*/Grimaud.app/Contents/Resources/app/dev-shell.mjs
import "../../../../../../out/main/index.js";
