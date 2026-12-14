export const pilotLocales = ['en', 'ru', 'fr'] as const;

export const blogCategories = [
  {
    key: 'guides',
    names: { en: 'Guides', ru: 'Руководства', fr: 'Guides pratiques' }
  },
  {
    key: 'news',
    names: {
      en: 'Store news',
      ru: 'Новости магазина',
      fr: 'Actualités de la boutique'
    }
  },
  {
    key: 'catalog',
    names: {
      en: 'Catalog tips',
      ru: 'Советы по каталогу',
      fr: 'Conseils catalogue'
    }
  }
] as const;

export const blogArticles = [
  {
    key: 'welcome',
    category: 'news',
    copy: {
      en: {
        title: 'Welcome to our test store',
        body: 'Start in the catalog, pick a category, and open a product card. You can switch languages and return to the same article.'
      },
      ru: {
        title: 'Добро пожаловать в тестовый магазин',
        body: 'Начните с каталога, выберите категорию и откройте карточку товара. Затем смените язык и вернитесь к этой же статье.'
      },
      fr: {
        title: 'Bienvenue dans notre boutique de test',
        body: 'Commencez par le catalogue, choisissez une catégorie et ouvrez une fiche produit. Vous pouvez changer de langue et revenir à ce même article.'
      }
    }
  },
  {
    key: 'find-a-product',
    category: 'guides',
    copy: {
      en: {
        title: 'How to find a product',
        body: 'Search by product name, narrow the results with the category filter, and compare the available variants before choosing one.'
      },
      ru: {
        title: 'Как найти товар в каталоге',
        body: 'Введите название товара, сузьте результаты фильтром по категории и сравните доступные варианты перед выбором.'
      },
      fr: {
        title: 'Comment trouver un produit',
        body: 'Recherchez le produit par son nom, affinez les résultats avec le filtre de catégorie et comparez les variantes avant de faire votre choix.'
      }
    }
  }
] as const;
