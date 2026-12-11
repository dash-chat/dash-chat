{ ... }:

{
  perSystem =
    { inputs', pkgs, ... }:
    {
      # One chromedriver per e2e Android device WebView major (physical
      # phones on 149-159, the emulator image on 124), each from its own
      # pinned nixpkgs rev. The e2e harness materializes this via
      # `nix build --out-link` and points Appium at it.
      packages.e2e-chromedrivers = pkgs.linkFarm "e2e-chromedrivers" [
        {
          name = "chromedriver-159";
          path = "${inputs'.nixpkgs-chromedriver-159.legacyPackages.chromedriver}/bin/chromedriver";
        }
        {
          name = "chromedriver-158";
          path = "${inputs'.nixpkgs-chromedriver-158.legacyPackages.chromedriver}/bin/chromedriver";
        }
        {
          name = "chromedriver-157";
          path = "${inputs'.nixpkgs-chromedriver-157.legacyPackages.chromedriver}/bin/chromedriver";
        }
        {
          name = "chromedriver-156";
          path = "${inputs'.nixpkgs-chromedriver-156.legacyPackages.chromedriver}/bin/chromedriver";
        }
        {
          name = "chromedriver-155";
          path = "${inputs'.nixpkgs-chromedriver-155.legacyPackages.chromedriver}/bin/chromedriver";
        }
        {
          name = "chromedriver-154";
          path = "${inputs'.nixpkgs-chromedriver-154.legacyPackages.chromedriver}/bin/chromedriver";
        }
        {
          name = "chromedriver-153";
          path = "${inputs'.nixpkgs-chromedriver-153.legacyPackages.chromedriver}/bin/chromedriver";
        }
        {
          name = "chromedriver-152";
          path = "${inputs'.nixpkgs-chromedriver-152.legacyPackages.chromedriver}/bin/chromedriver";
        }
        {
          name = "chromedriver-151";
          path = "${inputs'.nixpkgs-chromedriver-151.legacyPackages.chromedriver}/bin/chromedriver";
        }
        {
          name = "chromedriver-150";
          path = "${inputs'.nixpkgs-chromedriver-150.legacyPackages.chromedriver}/bin/chromedriver";
        }
        {
          name = "chromedriver-149";
          path = "${inputs'.nixpkgs-chromedriver-149.legacyPackages.chromedriver}/bin/chromedriver";
        }
        {
          name = "chromedriver-124";
          path = "${inputs'.nixpkgs-chromedriver-124.legacyPackages.chromedriver}/bin/chromedriver";
        }
      ];
    };
}
