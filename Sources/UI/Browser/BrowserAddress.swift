import Foundation

/// What a line typed into the Browser's address bar opens. Pure, so the
/// guesses are tested: a URL with a scheme as written, a local address over
/// http (a dev server rarely has a certificate), anything else that looks
/// like a host over https, and the rest as a web search.
enum BrowserAddress {
    static func url(from typed: String) -> URL? {
        let text = typed.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !text.isEmpty else { return nil }

        if let url = URL(string: text), let scheme = url.scheme?.lowercased(),
           ["http", "https", "file", "about"].contains(scheme) {
            return url
        }
        if !text.contains(" "), let url = URL(string: "http://" + text), let host = url.host {
            if TerminalLinkRoute.isLocalHost(host) || isIPv4(host) || host.hasSuffix(".local") {
                return url
            }
            if host.contains("."), url.port != nil || looksLikeDomain(host) {
                return URL(string: "https://" + text)
            }
        }
        var search = URLComponents(string: "https://www.google.com/search")!
        search.queryItems = [URLQueryItem(name: "q", value: text)]
        return search.url
    }

    private static func isIPv4(_ host: String) -> Bool {
        let parts = host.split(separator: ".", omittingEmptySubsequences: false)
        return parts.count == 4 && parts.allSatisfy { UInt8($0) != nil }
    }

    /// `example.com`, `a.b.dev`: a last label of letters, at least two.
    private static func looksLikeDomain(_ host: String) -> Bool {
        guard let tld = host.split(separator: ".").last, tld.count >= 2 else { return false }
        return tld.allSatisfy { $0.isLetter }
    }
}
