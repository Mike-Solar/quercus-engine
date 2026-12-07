# Quercus OFX 动画套件补全计划

> 关联 Issue：#9（依赖 #6）
> 更新日期：2026-12-08
> 状态：第 1、2 步已完成，其余步骤待实施。

## 1. 目标与现状

本计划用于补全普通 OFX 参数动画桥接、动态参数属性和高级轨道行为。实现复用
`NodeCore::KeyframeTrack`，不另建一套独立动画模型，也不混淆普通时间关键帧与
OFX Parametric 曲线。

#6 已提供以下基础：

- `NodeCore::KeyframeTrack` 的 Hold、Linear、Bezier 求值。
- 普通 OFX 参数到节点轨道的读取、写入、删除、复制和 Undo/Redo。
- worker 动画快照与 IPC。
- 项目 XML 的关键帧持久化。

主要后续缺口为 `paramCopy` 边界收紧、通知与重入、动态元数据同步，以及
loop、ping-pong、relative 和独立前后外推。

## 2. 参数能力矩阵

| 参数类型 | 时间求值 | 普通关键帧读写/复制 | Derivative/Integral |
| --- | --- | --- | --- |
| Double | 支持 | 支持 | 支持 |
| Double2D/3D | 支持 | 整值轨道、逐分量插值 | 返回 `ErrUnsupported` |
| Integer/2D/3D | 支持 | 支持，保留现有量化规则 | `ErrUnsupported` |
| RGB/RGBA | 支持 | 整值轨道、逐分量计算 | 支持所有 OFX 分量 |
| Bool/Choice | 返回静态值 | 不支持动画；动画修改返回明确错误 | `ErrUnsupported` |
| String/StrChoice | 返回静态字符串 | 仅支持静态值复制 | `ErrUnsupported` |
| Parametric | 仅走 Parametric Suite | 禁止写入普通时间轨道 | `ErrUnsupported` |

统一约束：

- `Animates=0` 的数值参数走静态路径，不允许通过 Suite 写入轨道。
- 非动画参数的 `GetNumKeys` 返回 0；非法索引、时间、句柄和不支持操作返回明确的
  OFX 状态。
- 失败时不得修改输出参数、节点值或轨道。
- worker 的动画快照只读；渲染期间的动画写入不得只修改临时实例后伪装成功。
- 普通时间关键帧与 Parametric 控制点保持独立。

## 3. 分阶段实施

### 3.1 第 1 步：能力测试和动画探针（已完成）

- 新增独立的 `org.quercus.test-plugin.animation` 测试插件，避免改变原有插件描述符。
- 覆盖 Double、Double2D/3D、Integer/2D/3D、RGB/RGBA、Bool、Choice、String 和
  Parametric。
- 通过 `animationProbe` 记录时间查询、关键帧写入、关键帧数量、导数和积分。
- 通过 `dynamicProbe` 修改 Secret、Enabled、Label、Hint、Min/Max 和 Choice 选项。
- 记录 `instanceChanged` 的参数名、reason、time、action 顺序和重入次数。
- 固化负时间、子帧、空轨道、单键轨道、非法索引、NaN/Inf 和静态参数回归语义。

主要文件：

- `crates/quercus-ofx-plugin/cbits/quercus_test_plugin.c`
- `crates/quercus-ofx-plugin/tests/animation_probe_test.rs`
- `crates/quercus-ofx-plugin/src/suites/param/tests.rs`

### 3.2 第 2 步：轨道导数、积分和 OFX 接线（已完成）

在 `KeyframeTrack` 上提供按分量计算的纯函数 API：

- `derivative_at(time, component)`。
- `integral(time1, time2, component)`。

数学语义：

- 空轨道由 OFX 层回退到静态值；单键、首键前和末键后的导数为 0。
- 静态值积分为 `value * (time2-time1)`。
- Hold 导数为 0，积分按常量段累计。
- Linear 导数为斜率，积分使用梯形面积。
- Bezier 复用现有 `x(u) -> u` 求解器，导数使用 `(dy/du)/(dx/du)`。
- Bezier 积分对 `y(u)x'(u)` 进行解析多项式积分，不使用依赖调用历史的数值采样。
- 反向积分交换区间并取负。
- 精确内部关键帧采用出段导数，末键采用入段导数。
- 切线退化、NaN/Inf 和非有限结果返回错误，不伪造数值。

OFX 边界：

- Double、RGB、RGBA 通过 C varargs shim 逐分量读取和写回。
- 所有结果先写入临时数组，成功后再写插件输出；失败时输出保持不变。
- Double2D/3D、Integer、Bool、Choice、String 和 Parametric 返回
  `kOfxStatErrUnsupported`。

主要文件：

- `crates/quercus-node/src/keyframe.rs`
- `crates/quercus-node/tests/value_keyframe_test.rs`
- `crates/quercus-ofx-plugin/cbits/ofx_param_shim.c`
- `crates/quercus-ofx-plugin/src/suites/param.rs`

### 3.3 第 3 步：收紧 `paramCopy` 和普通动画写入

- 在修改任何状态前完成句柄、类型、维度、时间和 range 校验。
- range 按源关键帧时间过滤，之后再应用 `dstOffset`；`[0,0]` 表示全部。
- 完整替换目标标准值和轨道，包括过滤结果为空时清空目标轨道，不能与旧轨道合并。
- 保留关键帧插值、Bezier 手柄和后续外推配置。
- 标准值与轨道通过一个命令提交，Undo/Redo 后同时恢复。
- 自复制、跨参数、跨实例和空源轨道使用相同语义。
- 成功提交后更新 `IsAnimating` 并发送通知，失败不能留下半更新状态。

主要复用 `crates/quercus-ofx-plugin/src/node.rs` 的原子替换命令。

### 3.4 第 4 步：统一 change 通知和重入保护

将参数修改后的处理集中为一条事务路径：

1. 修改节点并提交 Undo。
2. 更新参数属性和修订号。
3. 使相关缓存失效。
4. 发送 `instanceChanged` 和编辑器参数快照通知。

按来源区分 `UserEdited`、`PluginEdited`、`TimeChanged`。为每个实例增加重入守卫和
待处理变更队列：

- 插件写回触发的通知不得递归调用自身。
- 嵌套修改按确定顺序合并或排队。
- `paramEditBegin/End` 内的值、轨道和元数据修改合并为一条 Undo。
- 渲染 worker 不提供可写节点事务。

### 3.5 第 5 步：增量同步动态参数属性

在 Property Suite 写入完成后产生结构化属性变更事件；describe 阶段不触发节点同步。
提取初始节点创建和增量更新共用的“OFX 属性到 Input 元数据”映射：

- Secret → `input::flags::HIDDEN`。
- Enabled → 参数 enabled 元数据及 Inspector 消费接口。
- Label → `Input::display_name`。
- Hint → `tooltip`。
- Min/Max、DisplayMin/Max → 对应范围属性。
- ChoiceOption/ChoiceEnum/ChoiceOrder → 更新该输入的选项列表。

更新命令只快照并替换目标 `Input` 的元数据字段，不重建节点，也不触碰：

- `NodeId` 和稳定输入 `id`。
- `standard_values` 和关键帧轨道。
- 图连接、节点 behavior 和其他输入。
- 当前进行中的参数拖动状态。

编辑器继续通过带 revision 的不可变参数快照获取变化，UI 按 `input_id` 合并，而不是
重置整个参数面板。

### 3.6 第 6 步：可序列化的高级轨道行为

在 `KeyframeTrack` 上增加独立配置，而不是扩展 `Interpolation`：

```rust
enum ExtrapolationMode {
    Hold,
    Loop,
    PingPong,
    Relative,
}

struct TrackBehavior {
    pre: ExtrapolationMode,
    post: ExtrapolationMode,
}
```

默认 `Hold/Hold`，保证旧项目和现有行为不变。求值分两步：

1. 根据 pre/post 配置把外部时间映射到基础关键帧区间，同时记录周期号、ping-pong
   方向和 relative 偏移。
2. 复用原有 Hold/Linear/Bezier 段求值。

具体规则：

- Loop 使用周期取模，负时间使用欧几里得取模。
- Ping-pong 使用两倍周期并反转方向，端点不重复采样。
- Relative 每周期叠加 `last-first`，向量和颜色逐分量叠加。
- 空轨道回退静态值；单键或零周期轨道固定返回该键值，避免除零。
- 周期边界采用统一的左右导数规则。
- 跨周期积分按周期和关键帧边界拆段求和。
- Ease 仅作为 Bezier 手柄预设，不新增插值类型。

同步扩展项目 XML、worker IPC 和编辑器参数快照，新增字段均提供向后兼容默认值。

### 3.7 第 7 步：跨路径验收和文档收尾

测试分组：

- **数学**：Hold/Linear/Bezier、颜色多分量、反向积分、跨关键帧积分和切线退化。
- **边界**：子帧、负时间、空/单键轨道、非法索引、NaN/Inf、精确关键帧和周期边界。
- **事务**：set/delete/copy 的 Undo/Redo、空目标替换、跨实例复制、通知次数和重入。
- **动态属性**：值、轨道、连接和节点身份保持不变；同类插件实例互不影响。
- **高级行为**：四种模式、pre/post 独立组合、relative 多周期、保存/加载及 IPC 往返。
- **渲染一致性**：主进程/worker、预览/导出、随机 seek、worker 崩溃重试在相同节点
  时间得到相同结果。
- **回归**：静态参数和 Parametric Suite 测试全部保留。

建议验证命令：

```sh
cargo test -p quercus-node -- --test-threads=1
cargo test -p quercus-ofx-plugin -- --test-threads=1
cargo test -p quercus-render
cargo test -p quercus-engine
cargo test -p quercus-engine-rs
```

最后同步 `docs/ofx-host-coverage.md`，记录能力矩阵、外推语义和仍不支持的操作。

## 4. 推荐提交顺序

按“能力测试 → 数学查询 → copy/通知 → 动态属性 → 高级轨道 → 跨进程验收”拆分，
避免同时修改 Suite、节点求值、序列化和 UI 快照而难以定位回归。
