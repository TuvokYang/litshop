# 合成实验报告

以下数值、图形和文本仅用于本地渲染验收，不是真实论文证据或模型推断。

## 对照数据

| 样本 | 实测值（合成） | 预测值（合成） |
| :--- | ---: | ---: |
| A | 1.00 | 1.20 |
| B | 2.00 | 2.10 |
| C | 3.00 | 2.80 |

## 均方误差

```latex
\mathrm{MSE}=\frac{1}{n}\sum_{i=1}^{n}(y_i-\hat{y}_i)^2=0.03
```

## 对照图

```svg
<svg xmlns="http://www.w3.org/2000/svg" width="300" height="160" viewBox="0 0 300 160">
  <rect x="0" y="0" width="300" height="160" fill="#ffffff"/>
  <path d="M35 20V130H280" fill="none" stroke="#555555" stroke-width="1.5"/>
  <polyline points="65,105 155,70 245,35" fill="none" stroke="#34485d" stroke-width="2"/>
  <polyline points="65,98 155,66 245,42" fill="none" stroke="#8299ab" stroke-width="2" stroke-dasharray="5 3"/>
  <circle cx="65" cy="105" r="3" fill="#34485d"/>
  <circle cx="155" cy="70" r="3" fill="#34485d"/>
  <circle cx="245" cy="35" r="3" fill="#34485d"/>
  <text x="65" y="145" font-size="11" text-anchor="middle">A</text>
  <text x="155" y="145" font-size="11" text-anchor="middle">B</text>
  <text x="245" y="145" font-size="11" text-anchor="middle">C</text>
  <text x="12" y="18" font-size="10">y</text>
</svg>
```

## PNG 色块

![本地合成色块（24×12）](data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAABgAAAAMCAIAAAD3UuoiAAAAHElEQVR4nGNQDm0iiKZt3EcQMYwaNGrQqEH4EAB8Va+AL/D+KgAAAABJRU5ErkJggg==)

## HTML 摘要

```html
<section>
  <h3>合成摘要</h3>
  <p>本地测试数据，仅用于显示验收。</p>
  <ul>
    <li>三个合成样本</li>
    <li>均方误差 0.03</li>
  </ul>
</section>
```
