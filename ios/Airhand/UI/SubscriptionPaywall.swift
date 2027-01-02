import CoreImage.CIFilterBuiltins
import SwiftUI
import UIKit

struct SubscriptionPaywall: View {
    let account: AccountManager
    @Environment(\.dismiss) private var dismiss
    @Environment(\.openURL) private var openURL
    @Environment(\.verticalSizeClass) private var verticalSizeClass
    @Environment(\.dynamicTypeSize) private var typeSize
    private var inlinePayment: Bool { verticalSizeClass == .compact || typeSize.isAccessibilitySize }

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
    private let blue = Color(hex: 0x175BD7)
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
                VStack(alignment: .leading, spacing: 10) {
                    if let order {
                        checkout(order)
                    } else {
                        hero
                        if !loaded && error == nil { ProgressView().tint(blue) }
                        if !loaded && error != nil {
                            Button(text("重新加载", "Reload")) { Task { await load() } }.tint(blue)
                        }
                        if loaded && plans.isEmpty { Text(text("当前没有可购买的套餐。", "No plans are available to purchase.")).foregroundStyle(.secondary) }
                        if let plan {
                            let names = NSOrderedSet(array: plans.map(groupName)).array.compactMap { $0 as? String }
                            if names.count > 1 { tiers(names, current: groupName(plan)) }
                            details(plan)
                            Text(text("付款周期", "Billing period")).font(.subheadline.weight(.semibold))
                            let variants = plans.filter { groupName($0) == groupName(plan) }
                            VStack(spacing: 9) {
                                ForEach(variants.indices, id: \.self) { index in option(variants[index]) }
                            }
                        }
                    }
                    if let error { Text(error).font(.footnote).foregroundStyle(Color(red: 0.65, green: 0.19, blue: 0.12)) }
                }
                .frame(maxWidth: 680)
                .padding(16)
                .frame(maxWidth: .infinity)
                if inlinePayment { paymentBar }
            }
            .id(order != nil)
            .safeAreaInset(edge: .bottom) {
                if !inlinePayment { paymentBar }
            }
            .navigationTitle("Airhand Plus")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar { ToolbarItem(placement: .confirmationAction) {
                Button(L.t("done")) { dismiss() }.tint(blue).disabled(busy)
            } }
            .foregroundStyle(ink)
            .background {
                LinearGradient(colors: [Color(hex: 0xD5E9FF), ice, Color(hex: 0xF8FBFF)],
                               startPoint: .top, endPoint: .bottom).ignoresSafeArea()
            }
            .preferredColorScheme(.light)
            .task { await load() }
            .task(id: pending) { await watch(pending) }
        }
    }

    @ViewBuilder private var paymentBar: some View {
        if order == nil, let plan {
            VStack(spacing: 8) {
                let layout = typeSize.isAccessibilitySize
                    ? AnyLayout(VStackLayout(alignment: .leading, spacing: 4))
                    : AnyLayout(HStackLayout(spacing: 6))
                layout {
                    Text([text("本次应付", "Due now"), groupName(plan), period(plan)].joined(separator: " · "))
                        .font(.footnote).foregroundStyle(ink).lineLimit(typeSize.isAccessibilitySize ? nil : 2)
                    if !typeSize.isAccessibilitySize { Spacer(minLength: 0) }
                    Text(price(plan["priceCents"])).font(.title2.bold().monospacedDigit())
                        .foregroundStyle(ink).layoutPriority(1)
                }
                Button { Task { await buy() } } label: {
                    Text(busy ? text("正在创建订单…", "Creating order…") : text("支付宝支付", "Pay with Alipay"))
                        .font(.headline).foregroundStyle(.white)
                        .frame(maxWidth: .infinity, minHeight: 48)
                        .background(blue, in: RoundedRectangle(cornerRadius: 15))
                }.buttonStyle(.plain).disabled(busy)
            }
            .frame(maxWidth: 680).padding(.horizontal, 16).padding(.vertical, 12).frame(maxWidth: .infinity)
            .background(.regularMaterial)
        }
    }

    private var hero: some View {
        HStack {
            Text(text("选择适合你的套餐", "Choose your plan")).font(.title2.bold())
            Spacer()
            ZStack {
                RoundedRectangle(cornerRadius: 13).fill(Color(hex: 0x91BFFF)).offset(x: 12, y: -5)
                RoundedRectangle(cornerRadius: 13).fill(LinearGradient(
                    colors: [Color(hex: 0x90D7FF), blue], startPoint: .topLeading, endPoint: .bottomTrailing))
                RoundedRectangle(cornerRadius: 13).fill(.ultraThinMaterial)
                    .overlay(RoundedRectangle(cornerRadius: 13).stroke(.white))
                    .overlay(Image(systemName: "plus").font(.title.bold()).foregroundStyle(.white))
                    .offset(x: -12, y: 5)
            }
            .frame(width: 45, height: 45).rotationEffect(.degrees(14))
            .frame(width: 76, height: 60).accessibilityHidden(true)
        }
    }

    private func tiers(_ names: [String], current: String) -> some View {
        LazyVGrid(columns: [GridItem(.adaptive(minimum: 84), spacing: 4)], spacing: 4) {
            ForEach(names, id: \.self) { name in
                let active = name == current
                Button { chooseGroup(name) } label: {
                    Text(name).font(.subheadline.weight(.semibold)).foregroundStyle(active ? blue : ink)
                        .padding(.horizontal, 6).frame(maxWidth: .infinity, minHeight: 44)
                        .background(active ? Color.white : Color.clear, in: RoundedRectangle(cornerRadius: 12))
                        .contentShape(Rectangle())
                }
                .buttonStyle(.plain).accessibilityAddTraits(active ? .isSelected : [])
            }
        }
        .padding(4).background(blue.opacity(0.08), in: RoundedRectangle(cornerRadius: 16))
        .disabled(busy)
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
                VStack(alignment: .leading, spacing: 3) {
                    Text(period(item)).font(.headline).foregroundStyle(active ? blue : ink)
                    if let days = item["durationDays"] as? Int, days > 0, period(item) != text("\(days) 天", "\(days) days") {
                        Text(text("\(days) 天", "\(days) days")).font(.caption).foregroundStyle(ink.opacity(0.7))
                    }
                }
                Spacer()
                if active {
                    Image(systemName: "checkmark").font(.subheadline.bold()).foregroundStyle(blue)
                        .accessibilityHidden(true)
                }
                Text(price(item["priceCents"])).font(.headline.monospacedDigit())
            }
            .frame(minHeight: 44)
            .padding(.horizontal, 14).padding(.vertical, 8)
            .modifier(PlanGlass())
            .background(blue.opacity(active ? 0.1 : 0), in: RoundedRectangle(cornerRadius: 21))
            .overlay(RoundedRectangle(cornerRadius: 21).strokeBorder(active ? blue.opacity(0.72) : .white, lineWidth: active ? 1.5 : 1))
            .shadow(color: blue.opacity(active ? 0.12 : 0.05), radius: 12, y: 5)
        }.buttonStyle(.plain).disabled(busy)
            .accessibilityAddTraits(active ? .isSelected : [])
    }

    private func benefit(_ title: String, _ value: String) -> some View {
        HStack {
            Text(title)
            Spacer()
            Text(value).fontWeight(.semibold).monospacedDigit()
        }
        .font(.subheadline)
    }

    private func details(_ item: JSON) -> some View {
        let features = (item["features"] as? [JSON] ?? []).filter { $0["included"] as? Bool != false }
        let unlimited = text("不限", "Unlimited")
        return VStack(alignment: .leading, spacing: 8) {
            Text(groupName(item)).font(.title3.bold())
            if let badge = item["badge"] as? String, !badge.isEmpty {
                Text(badge).font(.caption.bold()).foregroundStyle(blue)
            }
            if let description = item["description"] as? String, !description.isEmpty {
                Text(description).font(.footnote).foregroundStyle(ink.opacity(0.76))
            }
            benefit(text("设备额度", "Devices"), (item["maxOwnedDevices"] as? NSNumber)?.stringValue ?? unlimited)
            benefit(text("并发会话", "Concurrent sessions"), (item["maxConcurrentSessions"] as? NSNumber)?.stringValue ?? unlimited)
            if let kbps = item["maxRelayKbps"] as? Int {
                let speed = (Double(kbps) / 1024).formatted(.number.precision(.fractionLength(0...1)))
                benefit(text("中继带宽", "Relay bandwidth"), kbps >= 1024 ? "\(speed) Mbps" : "\(kbps) kbps")
            }
            if !features.isEmpty { Divider() }
            ForEach(Array(features.enumerated()), id: \.offset) { pair in
                let feature = pair.element
                HStack(alignment: .firstTextBaseline) {
                    Image(systemName: "checkmark").foregroundStyle(blue).accessibilityHidden(true)
                    Text([feature["label"], feature["value"]].compactMap { $0 as? String }
                        .filter { !$0.isEmpty }.joined(separator: " · "))
                }.font(.footnote)
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading).padding(16)
        .background(Color.white.opacity(0.85), in: RoundedRectangle(cornerRadius: 20))
        .overlay(RoundedRectangle(cornerRadius: 20).stroke(.white))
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
