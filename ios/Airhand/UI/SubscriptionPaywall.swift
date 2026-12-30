import CoreImage.CIFilterBuiltins
import SwiftUI
import UIKit

struct SubscriptionPaywall: View {
    let account: AccountManager
    @Environment(\.dismiss) private var dismiss
    @Environment(\.openURL) private var openURL
    @State private var plans: [JSON] = []
    @State private var selected = ""
    @State private var order: JSON?
    @State private var qr: UIImage?
    @State private var paymentURL: URL?
    @State private var error: String?
    @State private var loaded = false
    @State private var busy = false

    private let ice = Color(red: 0.92, green: 0.96, blue: 1)
    private let ink = Color(red: 0.06, green: 0.14, blue: 0.26)
    private let blue = Color(red: 0.10, green: 0.31, blue: 0.72)
    private var chinese: Bool { L.zh }
    private func text(_ zh: String, _ en: String) -> String { chinese ? zh : en }
    private var pending: String { order?["status"] as? String == "pending" ? (order?["outTradeNo"] as? String ?? "") : "" }
    private var plan: JSON? { plans.first { ($0["id"] as? String) == selected } }

    private func price(_ cents: Any?) -> String {
        let value = (cents as? NSNumber)?.doubleValue ?? 0
        return (value / 100).formatted(.currency(code: "CNY"))
    }

    private func groupName(_ item: JSON) -> String {
        (item["name"] as? String ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
    }

    private func chooseGroup(_ name: String) {
        let variants = plans.filter { groupName($0) == name }
        let currentPeriod = plan?["billingPeriod"] as? String
        let match = variants.first { ($0["billingPeriod"] as? String) == currentPeriod }
            ?? variants.first { ($0["billingPeriod"] as? String) == "yearly" }
            ?? variants.first
        selected = match?["id"] as? String ?? ""
    }

    var body: some View {
        NavigationStack {
            ScrollView {
                VStack(alignment: .leading, spacing: 16) {
                    hero
                    if let order {
                        checkout(order)
                    } else {
                        Text(text("选择套餐", "Choose a plan")).font(.title2.bold())
                        if !loaded && error == nil { ProgressView().tint(blue) }
                        if !loaded && error != nil {
                            Button(text("重新加载", "Reload")) { Task { await load() } }.tint(blue)
                        }
                        if loaded && plans.isEmpty { Text(text("当前没有可购买的套餐。", "No plans are available to purchase.")).foregroundStyle(.secondary) }
                        if let plan {
                            let names = NSOrderedSet(array: plans.map(groupName)).array.compactMap { $0 as? String }
                            if names.count > 1 {
                                Menu {
                                    ForEach(names, id: \.self) { name in
                                        Button(name) { chooseGroup(name) }
                                    }
                                } label: {
                                    HStack {
                                        Text(text("套餐", "Plan")).foregroundStyle(ink)
                                        Spacer()
                                        Text(groupName(plan))
                                        Image(systemName: "chevron.up.chevron.down")
                                    }
                                    .padding(12)
                                    .modifier(PlanGlass())
                                }.disabled(busy)
                            }
                            Text(text("付款周期", "Billing period")).font(.subheadline.weight(.semibold))
                            let variants = plans.filter { groupName($0) == groupName(plan) }
                            ForEach(variants.indices, id: \.self) { index in option(variants[index]) }
                            details(plan)
                        }
                    }
                    if let error { Text(error).font(.footnote).foregroundStyle(Color(red: 0.65, green: 0.19, blue: 0.12)) }
                }
                .frame(maxWidth: 680)
                .padding(20)
                .frame(maxWidth: .infinity)
            }
            .safeAreaInset(edge: .bottom) {
                if order == nil, let plan {
                    VStack(spacing: 8) {
                        Button {
                            Task { await buy() }
                        } label: {
                            HStack {
                                Text(busy ? text("正在创建订单…", "Creating order…") : text("支付宝扫码支付", "Pay with Alipay"))
                                Spacer()
                                Text(price(plan["priceCents"]))
                            }
                            .font(.headline)
                            .padding(14)
                            .foregroundStyle(.white)
                            .background(LinearGradient(colors: [Color(red: 0.21, green: 0.43, blue: 0.84), blue], startPoint: .topLeading, endPoint: .bottomTrailing), in: Capsule())
                        }.disabled(busy)
                    }
                    .frame(maxWidth: 680).padding(20).frame(maxWidth: .infinity)
                    .background(.regularMaterial)
                }
            }
            .navigationTitle(L.t("account_upgrade_plan"))
            .navigationBarTitleDisplayMode(.inline)
            .toolbar { ToolbarItem(placement: .confirmationAction) {
                Button(L.t("done")) { dismiss() }.tint(blue).disabled(busy)
            } }
            .foregroundStyle(ink)
            .background {
                ZStack {
                    ice
                    RadialGradient(colors: [Color(red: 0.69, green: 0.83, blue: 1), ice.opacity(0)],
                                   center: .topTrailing, startRadius: 10, endRadius: 440)
                }.ignoresSafeArea()
            }
            .preferredColorScheme(.light)
            .task { await load() }
            .task(id: pending) { await watch(pending) }
        }
    }

    private var hero: some View {
        VStack(alignment: .leading, spacing: 12) {
            Text("AIRHAND PLUS").tracking(2).font(.caption.bold()).foregroundStyle(blue)
            Text(text("升级 Airhand Plus", "Upgrade to AirHand Plus")).font(.largeTitle.bold())
        }
        .frame(maxWidth: .infinity, alignment: .leading).padding(18)
        .background {
            RoundedRectangle(cornerRadius: 26)
                .fill(.ultraThinMaterial)
                .overlay {
                    RoundedRectangle(cornerRadius: 26)
                        .fill(LinearGradient(colors: [.white.opacity(0.76), blue.opacity(0.10)], startPoint: .topLeading, endPoint: .bottomTrailing))
                }
        }
        .overlay { RoundedRectangle(cornerRadius: 26).strokeBorder(.white.opacity(0.9)) }
        .shadow(color: blue.opacity(0.10), radius: 20, y: 8)
    }

    private func period(_ item: JSON) -> String {
        switch item["billingPeriod"] as? String {
        case "monthly": text("按月", "Monthly")
        case "quarterly": text("按季度", "Quarterly")
        case "yearly": text("按年", "Yearly")
        default:
            if let days = item["durationDays"] as? Int { text("\(days) 天", "\(days) days") }
            else { text("一次性", "One-time") }
        }
    }

    private func option(_ item: JSON) -> some View {
        let id = item["id"] as? String ?? ""
        let active = id == selected
        return Button { selected = id } label: {
            HStack(spacing: 10) {
                Image(systemName: active ? "largecircle.fill.circle" : "circle").foregroundStyle(blue)
                VStack(alignment: .leading, spacing: 3) {
                    Text(period(item)).font(.headline)
                    if let days = item["durationDays"] as? Int {
                        Text(text("\(days) 天", "\(days) days")).font(.caption).foregroundStyle(ink.opacity(0.7))
                    }
                }
                Spacer()
                Text(price(item["priceCents"])).font(.headline.monospacedDigit())
            }
            .padding(12)
            .modifier(PlanGlass())
            .overlay(RoundedRectangle(cornerRadius: 21).strokeBorder(active ? blue.opacity(0.72) : .white, lineWidth: active ? 1.5 : 1))
            .shadow(color: blue.opacity(active ? 0.12 : 0.05), radius: 12, y: 5)
        }.buttonStyle(.plain).disabled(busy)
    }

    private func details(_ item: JSON) -> some View {
        VStack(alignment: .leading, spacing: 8) {
            Text(item["name"] as? String ?? "").font(.headline)
            Text(price(item["priceCents"])).font(.title.bold())
            if let description = item["description"] as? String, !description.isEmpty { Text(description).font(.subheadline) }
            ForEach(Array((item["features"] as? [JSON] ?? []).enumerated()), id: \.offset) { pair in
                let feature = pair.element
                if feature["included"] as? Bool != false {
                    Label([feature["label"], feature["value"]].compactMap { $0 as? String }.joined(separator: " "), systemImage: "checkmark")
                        .font(.subheadline)
                }
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading).padding(16)
        .background(.regularMaterial, in: RoundedRectangle(cornerRadius: 21))
    }

    private func checkout(_ order: JSON) -> some View {
        VStack(spacing: 12) {
            Text(order["status"] as? String == "paid" ? text("支付成功", "Payment complete") :
                !pending.isEmpty ? text("支付宝扫码付款", "Scan with Alipay") : text("订单已结束", "Order ended")).font(.title2.bold())
            Text(price(order["totalAmountCents"]))
            if !pending.isEmpty, let paymentURL {
                Button {
                    openURL(paymentURL) { accepted in
                        if !accepted { error = text("无法打开支付宝，请使用二维码付款。", "Could not open Alipay. Use the QR code to pay.") }
                    }
                } label: {
                    Label(text("打开支付宝", "Open Alipay"), systemImage: "arrow.up.right")
                        .font(.headline).padding(12).foregroundStyle(.white)
                        .background(blue, in: RoundedRectangle(cornerRadius: 12))
                }.buttonStyle(.plain).disabled(busy)
            }
            if !pending.isEmpty, let qr {
                Image(uiImage: qr).interpolation(.none).resizable().frame(width: 196, height: 196)
                    .padding(14).background(.white, in: RoundedRectangle(cornerRadius: 14))
                    .accessibilityLabel(text("支付宝付款二维码", "Alipay payment QR code"))
            }
            if !pending.isEmpty {
                Text(text("可用另一台设备扫码，付款后自动刷新。", "Scan with another device. Your plan refreshes after payment.")).font(.footnote)
                Button(text("取消订单", "Cancel order")) { Task { await cancel() } }.tint(blue).disabled(busy)
            }
        }
        .frame(maxWidth: .infinity).padding(20)
        .background(.regularMaterial, in: RoundedRectangle(cornerRadius: 23))
        .overlay { RoundedRectangle(cornerRadius: 23).strokeBorder(.white) }
    }

    private func load() async {
        error = nil
        do {
            let result = try await account.payment("plans")
            plans = result["plans"] as? [JSON] ?? []
            selected = (plans.first { ($0["billingPeriod"] as? String) == "yearly" } ?? plans.first)?["id"] as? String ?? ""
            loaded = true
        } catch { if !Task.isCancelled { self.error = text("无法加载套餐，请重试。", "Could not load plans. Try again.") } }
    }

    private func buy() async {
        guard !busy, !selected.isEmpty else { return }
        busy = true; error = nil; qr = nil; paymentURL = nil
        defer { busy = false }
        do {
            let result = try await account.payment("checkout", fields: ["planId": selected])
            order = result["order"] as? JSON
            if let value = result["qrCode"] as? String {
                paymentURL = alipayURL(for: value)
                let filter = CIFilter.qrCodeGenerator()
                filter.message = Data(value.utf8)
                if let image = filter.outputImage, let cg = CIContext().createCGImage(image, from: image.extent) {
                    qr = UIImage(cgImage: cg)
                }
            }
            if order == nil || qr == nil { error = text("无法显示付款二维码。", "Could not show the payment QR code.") }
        } catch { self.error = text("无法创建支付订单。", "Could not create the payment order.") }
    }

    private func alipayURL(for value: String) -> URL? {
        guard let source = URLComponents(string: value), source.scheme == "https",
              source.host?.lowercased() == "qr.alipay.com", source.user == nil,
              source.password == nil, source.port == nil else { return nil }
        var launch = URLComponents()
        launch.scheme = "alipays"
        launch.host = "platformapi"
        launch.path = "/startapp"
        launch.queryItems = [
            URLQueryItem(name: "saId", value: "10000007"),
            URLQueryItem(name: "qrcode", value: value),
        ]
        // URLComponents can leave plus signs unescaped in query values.
        launch.percentEncodedQuery = launch.percentEncodedQuery?.replacingOccurrences(of: "+", with: "%2B")
        return launch.url
    }

    private func watch(_ code: String) async {
        guard !code.isEmpty else { return }
        while !Task.isCancelled {
            do {
                try await Task.sleep(for: .seconds(4))
                let result = try await account.payment("status", fields: ["orderNo": code])
                guard !Task.isCancelled, pending == code else { return }
                if let updated = result["order"] as? JSON {
                    if updated["status"] as? String == "paid" {
                        Task { await account.restore() }
                    }
                    order = updated
                    if updated["status"] as? String != "pending" { return }
                }
            } catch { if Task.isCancelled { return } }
        }
    }

    private func cancel() async {
        let code = pending
        guard !code.isEmpty, !busy else { return }
        busy = true
        defer { busy = false }
        do {
            let result = try await account.payment("cancel", fields: ["orderNo": code])
            let confirmed = result["order"] as? JSON
            if confirmed?["status"] as? String == "paid" {
                order = confirmed
                Task { await account.restore() }
            } else {
                order = nil
            }
            qr = nil; paymentURL = nil; error = nil
        } catch { self.error = text("暂时无法取消，请等待状态刷新。", "Could not cancel. Wait for the order status to refresh.") }
    }
}


private struct PlanGlass: ViewModifier {
    func body(content: Content) -> some View {
        let shape = RoundedRectangle(cornerRadius: 21)
        #if compiler(>=6.2)
        if #available(iOS 26, *) {
            content.glassEffect(.regular.tint(.white.opacity(0.28)).interactive(), in: shape)
        } else {
            content.background(.ultraThinMaterial, in: shape)
        }
        #else
        content.background(.ultraThinMaterial, in: shape)
        #endif
    }
}
