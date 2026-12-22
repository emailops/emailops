"""Which feature a changed file is attributed to."""
import unittest

from verify_changes import SHARED, feature_of


class FeatureOf(unittest.TestCase):
    def test_a_parent_module_of_several_features_is_shared(self):
        self.assertEqual(feature_of("src-tauri/src/models/mod.rs"), SHARED)
        self.assertEqual(feature_of("src-tauri/src/db/mod.rs"), SHARED)

    def test_a_module_with_its_own_prefix_ignores_the_prefixes_below_it(self):
        self.assertEqual(feature_of("src-tauri/src/db/accounts.rs"), "Cuentas y sincronización")

    def test_a_submodule_belongs_to_the_longest_prefix(self):
        self.assertEqual(feature_of("src-tauri/src/models/virtual_category.rs"), "Categorías virtuales y filtros por etiqueta")

    def test_an_unknown_file_stays_unmapped(self):
        self.assertEqual(feature_of("no/such/file.xyz"), "Transversal / sin mapear")


if __name__ == "__main__":
    unittest.main()
